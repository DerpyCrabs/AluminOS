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
                if let Some(mapped)=key(usage) {
                    if new.iter().chain(&old[..i]).any(|&u|key(u)==Some(mapped)) {continue;}
                    events[count]=Event::Key{key:mapped,state};count+=1;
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
        50=>Key::Us('#'),
        51..=56=>Key::Us(b";'`,./"[(usage-51) as usize] as char),
        57=>Key::CapsLock,58..=69=>Key::Function(usage-57),71=>Key::ScrollLock,
        73=>Key::Insert,74=>Key::Home,75=>Key::PageUp,76=>Key::Delete,77=>Key::End,78=>Key::PageDown,
        79=>Key::Right,80=>Key::Left,81=>Key::Down,82=>Key::Up,83=>Key::NumLock,
        84..=87=>Key::Us(b"/*-+"[(usage-84) as usize] as char),88=>Key::Enter,
        89..=99=>Key::Us(b"1234567890."[(usage-89) as usize] as char),
        100=>Key::Us('\\'),102=>Key::Power,103|134=>Key::Us('='),
        104..=115=>Key::Function(usage-91),
        127=>Key::Media(aluminos_input::MediaKey::Mute),
        128=>Key::Media(aluminos_input::MediaKey::VolumeUp),
        129=>Key::Media(aluminos_input::MediaKey::VolumeDown),
        133=>Key::Us(','),
        0xe0=>Key::LeftControl,0xe1=>Key::LeftShift,0xe2=>Key::LeftAlt,0xe3=>Key::LeftMeta,
        0xe4=>Key::RightControl,0xe5=>Key::RightShift,0xe6=>Key::RightAlt,0xe7=>Key::RightMeta,
        _=>return None,
    })
}
#[derive(Clone,Copy,Default,Debug)]
struct Field {offset:u16,size:u8,page:u16,usage:u16,relative:bool,min:i32,max:i32}
#[derive(Clone,Copy,Default)]
struct Globals {physical_min:i64,physical_max:i64,unit:u32,exponent:i8,report_id:Option<u8>,page:u16,min:i32,max:i32,size:u8,count:u16}
impl Globals {
    fn counts_per_mm(self) -> Option<u32> {
        let microns = match self.unit { 0x11 => 10_000i64, 0x13 => 25_400, _ => return None };
        let mut length = (self.physical_max - self.physical_min).checked_mul(microns)?;
        let mut counts = (i64::from(self.max) - i64::from(self.min)) * 1000;
        let scale = 10i64.pow(u32::from(self.exponent.unsigned_abs()));
        if self.exponent < 0 { counts = counts.checked_mul(scale)?; }
        else { length = length.checked_mul(scale)?; }
        if counts <= 0 || length <= 0 { return None; }
        u32::try_from(counts.checked_add(length / 2)? / length).ok().filter(|&v| v > 0)
    }
}
#[derive(Debug)]
struct SystemButton { id: u8, offset: u16, key: Key, held: bool }

impl SystemButton {
    fn update(&mut self, pressed: bool, sink: &mut dyn InputSink) {
        if self.held != pressed {
            self.held = pressed;
            sink.batch(&[Event::Key { key: self.key, state: if pressed { KeyState::Pressed } else { KeyState::Released } }]);
        }
    }
}

#[derive(Debug)]
struct MediaSelector { id: u8, max: u16, held: u16 }

impl MediaSelector {
    fn update(selectors: &mut [Self], index: usize, usage: u16, sink: &mut dyn InputSink) {
        let previous = selectors[index].held;
        if previous == usage { return; }
        selectors[index].held = usage;
        let mut events = [Event::Resynchronize; 2];
        let mut count = 0;
        for (value, down) in [(previous, false), (usage, true)] {
            if selectors.iter().enumerate().any(|(i, selector)| i != index && selector.held == value) {
                continue;
            }
            if let Some(event) = ConsumerButtons::input_event(value, down) {
                events[count] = event;
                count += 1;
            }
        }
        if count != 0 { sink.batch(&events[..count]); }
    }
}

#[derive(Debug, Default)]
struct Contact { confidence: Option<Field>, tip: Option<Field>, id: Option<Field>, x: Option<Field>, y: Option<Field> }

impl Field {
    fn coordinate(self, report: &[u8]) -> Result<i32> {
        let raw=self.unsigned(report);
        let value=if self.min<0 {
            ((raw << (32-self.size)) as i32) >> (32-self.size)
        } else {
            i32::try_from(raw).map_err(|_|Error::Descriptor)?
        };
        if !(self.min..=self.max).contains(&value) {return Err(Error::Descriptor);}
        Ok(value)
    }

    fn unsigned(self, report: &[u8]) -> u32 {
        (0..usize::from(self.size)).fold(0, |value, bit| {
            let at = usize::from(self.offset) + bit;
            value | (u32::from((report[at / 8] >> (at % 8)) & 1) << bit)
        })
    }
}

#[derive(Debug, Default)]
struct Touchpad {
    resolution: [Option<u32>;2],
    contacts: alloc::vec::Vec<Contact>,
    report_id: Option<u8>,
    bits: u16,
    previous: Option<(u32, i32, i32)>,
    scroll_anchor: Option<([u32;2],[i64;2])>,
    button: Option<Field>,
    pressed: Option<Button>,
}

impl Touchpad {
    fn report(&mut self, bytes: &[u8], sink: &mut dyn InputSink) -> Result<()> {
        if bytes.len() < usize::from(self.bits).div_ceil(8) {return Err(Error::Descriptor);}
        let mut next = None;
        let mut pair=[(0,0,0);2];
        let mut count=0;
        for contact in &self.contacts {
            let (Some(tip), Some(id), Some(x), Some(y)) =
                (contact.tip,contact.id,contact.x,contact.y) else {continue;};
            if tip.unsigned(bytes)==0 || contact.confidence.is_some_and(|field| field.unsigned(bytes)==0) {continue;}
            let point=(id.unsigned(bytes),x.coordinate(bytes)?,y.coordinate(bytes)?);
            if let Some(slot)=pair.get_mut(count) {*slot=point;}
            count+=1;
            if next.is_none() || self.previous.is_some_and(|p|p.0==point.0) {
                next=Some(point);
            }
        }
        let mut events = [Event::Resynchronize; 3];
        let mut n = 0;
        if let [Some(rx),Some(ry)]=self.resolution {
            if count==2 && pair[0].0!=pair[1].0 {
                let mut ids=[pair[0].0,pair[1].0];
                ids.sort_unstable();
                // Twice the centroid preserves half-count motion across reports.
                let position=[120*(i64::from(pair[0].1)+i64::from(pair[1].1)),
                              120*(i64::from(pair[0].2)+i64::from(pair[1].2))];
                let mut anchor=position;
                if let Some((previous_ids,previous))=self.scroll_anchor && previous_ids==ids {
                    anchor=previous;
                    for (i,(axis,resolution)) in [(Axis::X,rx),(Axis::Y,ry)].into_iter().enumerate() {
                        // Five millimetres of centroid motion produces one wheel step.
                        let unit=2*5*i64::from(resolution);
                        let distance=(position[i]-anchor[i])/unit;
                        if distance!=0 {
                            events[n]=Event::ScrollPrecise{axis,units:distance.clamp(i64::from(i32::MIN),i64::from(i32::MAX)) as i32};
                            n+=1;
                            anchor[i]+=distance*unit;
                        }
                    }
                }
                self.scroll_anchor=Some((ids,anchor));
            } else {
                self.scroll_anchor=None;
            }
            if count>=2 {next=None;}
        }
        if let (Some((old,x,y)),Some((id,nx,ny))) = (self.previous,next) {
            if old == id {
                for (axis,delta) in [(Axis::X,nx.saturating_sub(x)), (Axis::Y,ny.saturating_sub(y))] {
                    if delta != 0 {events[n]=Event::Relative{axis,delta};n+=1;}
                }
            }
        }
        self.previous = next;
        let pressed = self.button.is_some_and(|b| b.unsigned(bytes)!=0);
        if pressed != self.pressed.is_some() {
            // Choose on the mechanical down edge. A finger lifting during a drag
            // must not change which button the eventual up edge releases.
            let button = if pressed {
                let button = match count { 2 => Button::Secondary, 3 => Button::Middle, _ => Button::Primary };
                self.pressed = Some(button);
                button
            } else {
                self.pressed.take().unwrap()
            };
            events[n] = Event::Button { button, pressed };
            n += 1;
        }
        if n!=0 {sink.batch(&events[..n]);}
        Ok(())
    }
}

#[derive(Debug)]
pub struct Pointer {fields:[Field;16],count:usize,bits:u16,id:Option<u8>,buttons:u8,pad:Touchpad,system_buttons:alloc::vec::Vec<SystemButton>,selectors:alloc::vec::Vec<MediaSelector>}
impl Pointer {
    pub fn touchpad_resolution(&self) -> Option<[u32;2]> {
        Some([self.pad.resolution[0]?, self.pad.resolution[1]?])
    }
    pub fn parse(descriptor:&[u8])->Result<Self> {
        // Report IDs have independent input bit offsets. Try each distinct
        // layout in descriptor order, retaining only a usable pointer.
        let mut ids=alloc::vec::Vec::new();
        let mut at=0;
        while at<descriptor.len() {
            let prefix=descriptor[at];
            if prefix==0xfe {return Err(Error::Unsupported);}
            let size=match prefix&3 {3=>4,n=>usize::from(n)};
            let item=descriptor.get(at+1..at+1+size).ok_or(Error::Descriptor)?;
            if prefix & 0xfc == 0x84 {
                if item.len()!=1 || item[0]==0 {return Err(Error::Descriptor);}
                if !ids.contains(&item[0]) {ids.push(item[0]);}
            }
            at+=1+size;
        }
        if ids.is_empty() {return Self::parse_layout(descriptor,None);}
        let mut pointer = None;
        let mut touchpad = None;
        let mut selectors = alloc::vec::Vec::new();
        let mut system_buttons = alloc::vec::Vec::new();
        for id in ids {
            if let Ok(layout) = Self::parse_layout(descriptor, Some(id)) {
                if !layout.pad.contacts.is_empty() {touchpad = Some(layout);}
                else if layout.count == 0 { selectors.extend(layout.selectors); system_buttons.extend(layout.system_buttons); }
                else if pointer.is_none() { pointer = Some(layout); }
            }
        }
        let mut pointer = match (pointer,touchpad) {
            (Some(mut pointer), Some(pad)) => { pointer.pad = pad.pad; pointer }
            (Some(pointer), None) | (None, Some(pointer)) => pointer,
            _ => return Err(Error::Unsupported),
        };
        pointer.system_buttons = system_buttons;
        pointer.selectors = selectors;
        Ok(pointer)
    }
    fn parse_layout(descriptor:&[u8],id:Option<u8>)->Result<Self> {
        let mut g=Globals::default();let mut stack=[Globals::default();4];let mut depth=0;
        let mut usages=[0u16;32];let mut usages_count=0;let mut usage_min=None;let mut usage_max=None;
        let mut p=Self{fields:[Field::default();16],count:0,bits:if id.is_some(){8}else{0},id,buttons:0,pad:Touchpad::default(),system_buttons:alloc::vec::Vec::new(),selectors:alloc::vec::Vec::new()};
        let mut at=0;let mut collection=0usize;let mut pad_depth=None;let mut finger_depth=None;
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
                (1,3)=>g.physical_min=i64::from(signed),
                (1,4)=>g.physical_max=if g.physical_min<0 {i64::from(signed)}else{i64::from(unsigned)},
                (1,5)=>g.exponent=(((unsigned as u8) << 4) as i8)>>4,
                (1,6)=>g.unit=unsigned,
                (1,7)=>{if unsigned>32 {return Err(Error::Unsupported);}g.size=unsigned as u8;},
                (1,8)=>{
                    g.report_id=Some(unsigned as u8);
                },
                (1,9)=>{g.count=u16::try_from(unsigned).map_err(|_|Error::Unsupported)?;},
                (1,10)=>{if depth==stack.len(){return Err(Error::Unsupported);}stack[depth]=g;depth+=1;},
                (1,11)=>{if depth==0{return Err(Error::Descriptor);}depth-=1;g=stack[depth];},
                (2,0)=>{if usages_count==usages.len() || unsigned>65535 {return Err(Error::Unsupported);}usages[usages_count]=unsigned as u16;usages_count+=1;},
                (2,1)=>usage_min=Some(u16::try_from(unsigned).map_err(|_|Error::Unsupported)?),
                (2,2)=>usage_max=Some(u16::try_from(unsigned).map_err(|_|Error::Unsupported)?),
                (0,8) if g.report_id==id=>{
                    if g.size==0 || g.count==0 {return Err(Error::Descriptor);}
                    let end=u32::from(p.bits)+u32::from(g.size)*u32::from(g.count);
                    if end>512 {return Err(Error::Unsupported);}
                    if unsigned&1==0 {
                        if unsigned&2==0 {
                            // A single selector with equal usage and logical ranges
                            // carries its Consumer usage directly, little endian.
                            if p.bits != 8 || g.page != 12 || g.size != 16 || g.count != 1 ||
                                !(0..=1).contains(&g.min) || usage_min.map(i32::from) != Some(g.min) ||
                                usage_max.map(i32::from) != Some(g.max) || g.max < g.min || unsigned & 4 != 0 {
                                return Err(Error::Unsupported);
                            }
                            p.selectors.push(MediaSelector { id: id.ok_or(Error::Unsupported)?, max: g.max as u16, held: 0 });
                        } else {
                        for index in 0..g.count {
                            let usage=if (index as usize)<usages_count {usages[index as usize]}
                                else if let (Some(min),Some(max))=(usage_min,usage_max) {
                                    let value=min.checked_add(index).ok_or(Error::Descriptor)?;
                                    if value>max {return Err(Error::Descriptor);}value
                                } else {return Err(Error::Descriptor);};
                            if g.page == 1 && (0x81..=0x83).contains(&usage) && g.size == 1
                                && (g.min, g.max) == (0, 1) && unsigned & 4 == 0 {
                                let key = match usage { 0x81 => Key::Power, 0x82 => Key::Sleep, _ => Key::Wake };
                                p.system_buttons.push(SystemButton { id: id.ok_or(Error::Unsupported)?, offset: p.bits + index, key, held: false });
                            }
                            if pad_depth.is_some() {
                                let field=Field{offset:p.bits+index*u16::from(g.size),size:g.size,page:g.page,usage,relative:false,min:g.min,max:g.max};
                                if finger_depth.is_some() {
                                    if g.page==1 && matches!(usage,0x30|0x31) { p.pad.resolution[usize::from(usage-0x30)]=g.counts_per_mm(); }
                                    let c=p.pad.contacts.last_mut().ok_or(Error::Descriptor)?;
                                    match (g.page,usage) {
                                        (13,0x47)=>c.confidence=Some(field),(13,0x42)=>c.tip=Some(field),(13,0x51)=>c.id=Some(field),
                                        (1,0x30)=>c.x=Some(field),(1,0x31)=>c.y=Some(field),_=>{}
                                    }
                                } else if (g.page,usage)==(9,1) {p.pad.button=Some(field);}
                                continue;
                            }
                            if (g.page==1 && matches!(usage,0x30|0x31|0x38)) || (g.page==0x0c && usage==0x238 && unsigned&4!=0)
                                || (g.page==9 && (1..=5).contains(&usage)) {
                                if p.count==p.fields.len() || g.max<g.min {return Err(Error::Unsupported);}
                                p.fields[p.count]=Field{offset:p.bits+index*u16::from(g.size),size:g.size,page:g.page,usage,relative:unsigned&4!=0,min:g.min,max:g.max};p.count+=1;
                            }
                        }
                        }
                    }
                    p.bits=end as u16;
                },
                (0,10)=>{
                    collection+=1;
                    if g.page==13 && usages_count==1 {
                        if usages[0]==5 && unsigned==1 {pad_depth=Some(collection);}
                        if pad_depth.is_some() && usages[0]==0x22 && g.report_id==id {
                            p.pad.contacts.push(Contact::default());finger_depth=Some(collection);
                        }
                    }
                },
                (0,12)=>{if finger_depth==Some(collection){finger_depth=None;} if pad_depth==Some(collection){pad_depth=None;} collection=collection.checked_sub(1).ok_or(Error::Descriptor)?;},
                _=>{}
            }
            if kind==0 {usages_count=0;usage_min=None;usage_max=None;}
        }
        if depth!=0 || collection!=0 {return Err(Error::Descriptor);}
        if !p.pad.contacts.is_empty() {
            if p.pad.contacts.iter().any(|c| c.tip.is_none() || c.id.is_none() || c.x.is_none() || c.y.is_none()) {return Err(Error::Unsupported);}
            p.pad.report_id=id;p.pad.bits=p.bits;return Ok(p);
        }
        if !p.system_buttons.is_empty() && p.count == 0 { return Ok(p); }
        if !p.selectors.is_empty() {
            return if p.bits==24 && p.count==0 {Ok(p)} else {Err(Error::Unsupported)};
        }
        if ![0x30,0x31].iter().all(|u|p.fields[..p.count].iter().any(|f|f.page==1 && f.usage==*u)) {return Err(Error::Descriptor);}
        Ok(p)
    }
    pub fn absolute(&self)->bool {self.fields[..self.count].iter().any(|f|f.page==1 && f.usage==0x30 && !f.relative)}
    pub fn report(&mut self,bytes:&[u8],sink:&mut dyn InputSink)->Result<()> {
        if !self.pad.contacts.is_empty() && self.pad.report_id.is_none_or(|id| bytes.first()==Some(&id)) {
            return self.pad.report(bytes,sink);
        }
        if let Some(id)=self.id {
            let report_id = *bytes.first().ok_or(Error::Descriptor)?;
            if report_id != id {
                if self.system_buttons.iter().any(|b| b.id == report_id && usize::from(b.offset / 8) >= bytes.len()) {
                    return Err(Error::Descriptor);
                }
                for button in self.system_buttons.iter_mut().filter(|b| b.id == report_id) {
                    button.update(bytes[usize::from(button.offset / 8)] & (1 << (button.offset % 8)) != 0, sink);
                }
                if let Some(index) = self.selectors.iter().position(|s| s.id == report_id) {
                    let payload = bytes.get(1..3).ok_or(Error::Descriptor)?;
                    let usage = u16::from_le_bytes([payload[0], payload[1]]);
                    if usage > self.selectors[index].max { return Err(Error::Descriptor); }
                    MediaSelector::update(&mut self.selectors, index, usage, sink);
                }
                return Ok(());
            }
        }
        if bytes.len()<usize::from(self.bits).div_ceil(8) {return Err(Error::Descriptor);}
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
            } else if f.page==0x0c {
                // HID Consumer AC Pan increases to the right, like REL_HWHEEL.
                (value!=0).then_some(Event::Scroll{axis:Axis::X,steps:value})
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
        if let Some(button) = self.pad.pressed.take() {sink.batch(&[Event::Button{button,pressed:false}]);}
        for button in &mut self.system_buttons { button.update(false, sink); }
        self.pad.previous=None; self.pad.scroll_anchor=None;
        for index in 0..self.selectors.len() { MediaSelector::update(&mut self.selectors, index, 0, sink); }
        let mut events=[Event::Resynchronize;5];let mut count=0;
        for usage in 1..=5 {if self.buttons&(1<<(usage-1))!=0 {events[count]=Event::Button{button:button(usage),pressed:false};count+=1;}}
        self.buttons=0;if count!=0 {sink.batch(&events[..count]);}
    }
}
fn button(usage:u16)->Button {match usage {1=>Button::Primary,2=>Button::Secondary,3=>Button::Middle,4=>Button::Back,_=>Button::Forward}}

/// One Consumer Control application reporting a bitmap of independently held buttons.
pub struct ConsumerButtons {
    usages: [u16; 32],
    bits: usize,
    id: Option<u8>,
    held: u32,
}

impl ConsumerButtons {
    pub fn parse(descriptor: &[u8]) -> Result<Self> {
        let mut layout = Self { usages: [0; 32], bits: 0, id: None, held: 0 };
        let mut local = alloc::vec::Vec::new();
        let (mut page, mut size, mut count) = (0, 0, 0usize);
        let mut application = false;
        let mut complete = false;
        let mut at = 0;
        while at < descriptor.len() {
            let prefix = descriptor[at];
            let length = match prefix & 3 { 3 => 4, n => usize::from(n) };
            let bytes = descriptor.get(at+1..at+1+length).ok_or(Error::Descriptor)?;
            at += 1+length;
            let mut raw = [0; 4];
            raw[..length].copy_from_slice(bytes);
            let value = u32::from_le_bytes(raw);
            match prefix & 0xfc {
                0x04 => page = value,
                0x08 if page == 0x0c && local.len() < 32 => local.push(u16::try_from(value).map_err(|_| Error::Descriptor)?),
                0xa0 if !complete && !application && value == 1 && local.as_slice() == [1] => {
                    application = true;
                    local.clear();
                }
                0xc0 if application => { complete = true; application = false; }
                0x84 if application && layout.bits == 0 && layout.id.is_none() && (1..=255).contains(&value) =>
                    layout.id = Some(value as u8),
                0x74 => size = value,
                0x94 => count = value as usize,
                0x80 if application && size == 1 && count > 0 && count <= 32-layout.bits => {
                    if value & 1 == 0 {
                        if page != 0x0c || value & 6 != 2 || local.len() != count { return Err(Error::Unsupported); }
                        layout.usages[layout.bits..layout.bits+count].copy_from_slice(&local);
                    }
                    layout.bits += count;
                    local.clear();
                }
                0x14 | 0x24 => {}
                _ => return Err(Error::Unsupported),
            }
        }
        if !complete || application || layout.bits == 0 {return Err(Error::Descriptor);}
        Ok(layout)
    }

    pub fn report(&mut self, bytes: &[u8], mut change: impl FnMut(u16, bool)) -> Result<()> {
        let payload = match self.id {
            Some(id) if bytes.first() == Some(&id) => &bytes[1..],
            Some(_) if !bytes.is_empty() => return Ok(()),
            _ => bytes,
        };
        if payload.len() != self.bits.div_ceil(8) {return Err(Error::Descriptor);}
        let mut raw = [0; 4];
        raw[..payload.len()].copy_from_slice(payload);
        let state = u32::from_le_bytes(raw);
        for (bit, usage) in self.usages[..self.bits].iter().copied().enumerate() {
            let mask = 1 << bit;
            if usage != 0 && (self.held ^ state) & mask != 0 {change(usage, state & mask != 0);}
        }
        self.held = state;
        Ok(())
    }
}

impl ConsumerButtons {
    fn input_event(usage: u16, down: bool) -> Option<Event> {
        use aluminos_input::MediaKey::*;
        let key = match usage {
            0xe9 => VolumeUp, 0xea => VolumeDown, 0xe2 => Mute,
            0xb5 => NextTrack, 0xb6 => PreviousTrack, 0xb3 => FastForward,
            0xcd => PlayPause, 0xb7 => Stop, _ => return None,
        };
        Some(Event::Key { key: Key::Media(key), state: if down { KeyState::Pressed } else { KeyState::Released } })
    }

    pub fn input(&mut self, bytes: &[u8], sink: &mut dyn InputSink) -> Result<()> {
        let mut events = [Event::Resynchronize; 32];
        let mut count = 0;
        self.report(bytes, |usage, down| {
            if let Some(event) = Self::input_event(usage, down) {
                events[count] = event;
                count += 1;
            }
        })?;
        if count != 0 { sink.batch(&events[..count]); }
        Ok(())
    }

    pub fn disconnect(&mut self, sink: &mut dyn InputSink) {
        let mut report = [0; 5];
        let mut length = self.bits.div_ceil(8);
        if let Some(id) = self.id { report[0] = id; length += 1; }
        let _ = self.input(&report[..length], sink);
    }
}

#[cfg(test)]
mod keyboard_mapping_tests {
    use super::*;

    #[test]
    fn keypad_enter_holds_enter_until_both_keys_are_released() {
        #[derive(Default)]
        struct Sink(alloc::vec::Vec<Event>);
        impl InputSink for Sink {
            fn batch(&mut self, events: &[Event]) { self.0.extend_from_slice(events); }
        }
        let mut keyboard = Keyboard::default();
        let mut sink = Sink::default();
        for [first, second] in [[40, 0], [40, 88], [88, 0], [0, 0]] {
            keyboard.report(&[0, 0, first, second, 0, 0, 0, 0], &mut sink).unwrap();
        }
        assert_eq!(sink.0.as_slice(), &[
            Event::Key { key: Key::Enter, state: KeyState::Pressed },
            Event::Key { key: Key::Enter, state: KeyState::Released },
        ]);
    }
}
