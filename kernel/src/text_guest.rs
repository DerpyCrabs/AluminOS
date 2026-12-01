//! System-owned two-editor exercise driven only by native input batches.
use alloc::{string::String, format};
use aluminos_desktop::{Desktop,WindowId};
use aluminos_font::Font;
use aluminos_input::{Event,InputSink,Key,KeyState,Button};
use aluminos_interaction::{Interaction,ClientId,InputMethod};
use aluminos_scene::{Frame,Color,Rect};
use aluminos_text::{Editor,TextInput};

#[derive(Debug)]
pub enum Error { Font(aluminos_font::Error), Scene(aluminos_scene::Error), Text(aluminos_text::Error), Input, Display, Serial, Firmware, Timeout }
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Font(error) => write!(f, "font: {error:?}"),
            Self::Scene(error) => write!(f, "scene: {error:?}"),
            Self::Text(error) => write!(f, "text: {error:?}"),
            error => write!(f, "{error:?}"),
        }
    }
}
impl From<aluminos_font::Error> for Error {fn from(e:aluminos_font::Error)->Self{Self::Font(e)}}
impl From<aluminos_scene::Error> for Error {fn from(e:aluminos_scene::Error)->Self{Self::Scene(e)}}
impl From<aluminos_text::Error> for Error {fn from(e:aluminos_text::Error)->Self{Self::Text(e)}}

pub struct State {
    desktop:Desktop, windows:[WindowId;2], editors:[Editor;2], focused:Option<usize>,
    system:Interaction, input:TextInput, font:Font, frame:Frame,
    primary:bool, seen_preedit:bool, seen_pinyin:bool, paste_released:bool, invalid:bool,
}
impl State {
    pub fn new()->Result<Self,Error>{
        let mut desktop=Desktop::new(1024,768)?;
        let a=desktop.add_window(Rect{x:96,y:112,width:520,height:360},Color::rgba(225,231,240,255))?;
        let b=desktop.add_window(Rect{x:448,y:240,width:420,height:300},Color::rgba(238,241,246,255))?;
        Ok(Self{desktop,windows:[a,b],editors:[Editor::new(ClientId(1),String::new()),Editor::new(ClientId(2),String::new())],
            focused:None,system:Interaction::new(),input:TextInput::new(),font:Font::embedded()?,frame:Frame::new(1024,768,4096)?,
            primary:false,seen_preedit:false,seen_pinyin:false,paste_released:false,invalid:false})
    }
    pub fn source(&self)->&str{self.editors[0].display().text}
    pub fn destination(&self)->&str{self.editors[1].display().text}
    pub fn preedit_ready(&self)->bool{
        let d=self.editors[0].display();
        self.focused==Some(0)&&d.text=="caf"&&d.preedit.is_some_and(|p|p.text=="´")
    }
    pub fn pinyin_ready(&self)->bool{
        let d=self.editors[0].display();
        self.system.input_method()==InputMethod::PinyinTest && self.focused==Some(0)
            && d.text=="café " && d.preedit.is_some_and(|p|p.text=="nihao")
    }
    pub fn complete(&self)->bool{
        let m=self.input.modifiers();
        !self.invalid && self.seen_preedit && self.seen_pinyin && self.paste_released && !self.primary
            && !m.control && !m.alt && !m.shift && !m.meta
            && self.focused==Some(1) && self.source()=="café 你好" && self.destination()=="café 你好"
            && self.editors.iter().all(|e|e.display().preedit.is_none())
    }
    fn focus(&mut self,next:Option<usize>)->Result<(),Error>{
        if self.focused==next{return Ok(())}
        let (a,b)=self.editors.split_at_mut(1);
        match (self.focused,next) {
            (Some(0),Some(1))=>self.input.focus(&mut self.system,Some(&mut a[0]),Some(&mut b[0]))?,
            (Some(1),Some(0))=>self.input.focus(&mut self.system,Some(&mut b[0]),Some(&mut a[0]))?,
            (None,Some(0))=>self.input.focus(&mut self.system,None,Some(&mut a[0]))?,
            (None,Some(1))=>self.input.focus(&mut self.system,None,Some(&mut b[0]))?,
            (Some(0),None)=>self.input.focus(&mut self.system,Some(&mut a[0]),None)?,
            (Some(1),None)=>self.input.focus(&mut self.system,Some(&mut b[0]),None)?,
            _=>return Err(Error::Input),
        }
        self.focused=next;Ok(())
    }
    fn event(&mut self,event:Event)->Result<(),Error>{
        self.desktop.batch(core::slice::from_ref(&event));
        let focused=self.desktop.focused().and_then(|id|self.windows.iter().position(|&w|w==id));
        self.focus(focused)?;
        if let Event::Button{button:Button::Primary,pressed}=event {self.primary=pressed;}
        if event==Event::Resynchronize {self.invalid=true;}
        self.input.handle(&mut self.system,self.focused.map(|i|&mut self.editors[i]),event)?;
        self.seen_preedit |= self.preedit_ready();
        self.seen_pinyin |= self.pinyin_ready();
        if matches!(event,Event::Key{key:Key::Us('v'),state:KeyState::Released})&&self.focused==Some(1)&&self.destination()=="café 你好" {self.paste_released=true;}
        Ok(())
    }
    pub fn render(&mut self)->Result<&Frame,Error>{
        for i in 0..2 {
            let d=self.editors[i].display();
            let (text,caret,preedit)=if let Some(p)=d.preedit {
                let text=format!("{}{}{}",&d.text[..p.replacement.start],p.text,&d.text[p.replacement.end..]);
                let end=p.replacement.start+p.text.len();
                (text,end,Some(p.replacement.start..end))
            }else{(String::from(d.text),d.caret,None)};
            let mut line=self.font.draw_line(&text,24,Color::rgba(20,24,32,255),if i==0{520}else{420})?;
            if preedit.is_none() && !d.selection.is_empty() {
                if let Some(r)=line.metrics.range_rect(d.selection) {background(&mut line.frame,r,[164,193,235]);}
            }
            let composing=preedit.is_some();
            if let Some(range)=preedit {
                if let Some(r)=line.metrics.underline_rect(range){fill(&mut line.frame,r,[40,80,180,255]);}
            }
            if self.focused==Some(i) {
                if let Some(x)=line.metrics.caret_x(caret){let h=line.frame.height();fill(&mut line.frame,Rect{x,y:0,width:2,height:h},if composing {[20,24,32,255]} else {[0,0,0,255]});}
            }
            let (label,color)=match self.system.input_method(){
                InputMethod::Latin => ("Latin  |  Ctrl+Space",Color::rgba(40,80,180,255)),
                InputMethod::PinyinTest => ("Pinyin  |  Ctrl+Space",Color::rgba(20,100,60,255)),
            };
            let label=self.font.draw_line(label,16,color,240)?;
            let mut content=Frame::new(line.frame.width(),80,line.frame.stride())?;
            for y in 0..line.frame.height() as usize {
                let start=y*content.stride();
                content.bytes_mut()[start..start+line.frame.stride()].copy_from_slice(&line.frame.bytes()[y*line.frame.stride()..(y+1)*line.frame.stride()]);
            }
            for y in 0..label.frame.height() as usize {
                let start=(48+y)*content.stride();
                content.bytes_mut()[start..start+label.frame.stride()].copy_from_slice(&label.frame.bytes()[y*label.frame.stride()..(y+1)*label.frame.stride()]);
            }
            self.desktop.set_content(self.windows[i],content.freeze()?)?;
        }
        self.desktop.render(&mut self.frame);Ok(&self.frame)
    }
}
impl InputSink for State {fn batch(&mut self,events:&[Event]) {for &event in events {if self.event(event).is_err(){self.invalid=true;}}}}
fn pixels(frame:&mut Frame,r:Rect,mut f:impl FnMut(&mut[u8])){
    let x0=i64::from(r.x).max(0);let y0=i64::from(r.y).max(0);
    let x1=(i64::from(r.x)+i64::from(r.width)).min(i64::from(frame.width()));
    let y1=(i64::from(r.y)+i64::from(r.height)).min(i64::from(frame.height()));
    for y in y0..y1 {for x in x0..x1 {let o=y as usize*frame.stride()+x as usize*4;f(&mut frame.bytes_mut()[o..o+4]);}}
}
fn fill(frame:&mut Frame,r:Rect,color:[u8;4]){pixels(frame,r,|p|p.copy_from_slice(&color));}
fn background(frame:&mut Frame,r:Rect,color:[u8;3]){pixels(frame,r,|p|{let a=u32::from(p[3]);for c in 0..3 {p[c]=(u32::from(p[c])+(u32::from(color[c])*(255-a)+127)/255)as u8;}p[3]=255;});}

#[cfg(not(test))]
mod native {
    use super::*;
    use alloc::boxed::Box;
    use aluminos_acpi::host::{Host,InterruptState};
    use aluminos_input::InputSource;
    use crate::{acpi_host::BootstrapHost,input_device::NativeInput};
    struct Mask<'a>{host:&'a BootstrapHost,token:Option<InterruptState>}
    impl<'a> Mask<'a>{fn new(host:&'a BootstrapHost)->Self{Self{host,token:Some(host.disable_interrupts())}}}
    impl Drop for Mask<'_>{fn drop(&mut self){self.host.restore_interrupts(self.token.take().expect("owned mask"));}}
    pub fn run(host:&BootstrapHost,devices:&mut[NativeInput],display:&mut dyn aluminos_display::Display,serial:&mut impl core::fmt::Write)->Result<(),Error>{
        if devices.len()!=2 || devices.iter().filter(|d|d.capabilities().keyboard).count()!=1 || devices.iter().filter(|d|d.capabilities().absolute_pointer).count()!=1{return Err(Error::Input)}
        writeln!(serial,"AluminOS: FONT begin heap-used={}",crate::HEAP.used_bytes()).map_err(|_|Error::Serial)?;
        let mut state={let _mask=Mask::new(host);Box::new(State::new()?)};
        writeln!(serial,"AluminOS: FONT loaded heap-used={}",crate::HEAP.used_bytes()).map_err(|_|Error::Serial)?;
        {let _mask=Mask::new(host);display.present(state.render()?).map_err(|_|Error::Display)?;}
        writeln!(serial,"AluminOS: TEXT ready editors=2").map_err(|_|Error::Serial)?;
        let deadline=host.now_ns().saturating_add(60_000_000_000);let mut preedit=false;let mut pinyin=false;
        let mut reported_focus=None;
        let mut copy_finished=false;
        loop {
            let mut received=0;
            {let _mask=Mask::new(host);
                for d in devices.iter_mut(){received+=d.poll(256,&mut *state).map_err(|_|Error::Input)?;}
                if received!=0 {display.present(state.render()?).map_err(|_|Error::Display)?;}
            }
            if !state.primary && reported_focus!=state.focused {
                reported_focus=state.focused;
                if let Some(editor)=reported_focus {
                    writeln!(serial,"AluminOS: text editor focused={editor}").map_err(|_|Error::Serial)?;
                }
            }
            if !copy_finished && state.source()=="café 你好" && !state.input.modifiers().control
                && !state.editors[0].display().selection.is_empty() {
                writeln!(serial,"AluminOS: text source selection released").map_err(|_|Error::Serial)?;
                copy_finished=true;
            }
            if state.preedit_ready()&&!preedit {writeln!(serial,"AluminOS: TEXT preedit=acute text=caf").map_err(|_|Error::Serial)?;preedit=true;}
            if state.pinyin_ready()&&!pinyin {writeln!(serial,"AluminOS: TEXT preedit=pinyin spelling=nihao").map_err(|_|Error::Serial)?;pinyin=true;}
            if state.invalid {return Err(Error::Input)}
            if state.complete()&&preedit&&pinyin {writeln!(serial,"AluminOS: TEXT result source={} destination={} composition=system clipboard=system",state.source(),state.destination()).map_err(|_|Error::Serial)?;return Ok(())}
            host.dispatch().map_err(|_|Error::Firmware)?;
            if host.now_ns()>=deadline{return Err(Error::Timeout)}
            host.stall_us(50);
        }
    }
}
#[cfg(not(test))]
pub use native::run;
