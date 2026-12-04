//! Native input test desktop. Real device batches drive retained windows.
//! This proves key delivery, not text composition or browser input.
use aluminos_input::{Event,InputSink,Key,KeyState};
use aluminos_desktop::{Desktop,WindowId,shell::{Registry,AppWindowId,ViewId,WindowRole}};
use aluminos_scene::{Color,Frame,Point,Rect};

pub struct State { desktop:Desktop, frame:Frame, top:WindowId, registry:Registry, app:AppWindowId, first_view:ViewId, reopened:bool, keys:usize, releases:usize, held:[bool;2], gestures:u8, pointer_held:bool, invalid:bool }
impl State {
 pub fn new()->Result<Self,aluminos_scene::Error> {
  let mut desktop=Desktop::new(1024,768)?;
  let mut registry=Registry::new(1);
  registry.create(&mut desktop,WindowRole::Application,Rect{x:96,y:112,width:520,height:360},Color::rgba(225,231,240,255))?;
  let app=registry.create(&mut desktop,WindowRole::Application,Rect{x:448,y:240,width:420,height:300},Color::rgba(238,241,246,255))?;
  let top=registry.window(app).ok_or(aluminos_scene::Error::InvalidNode)?;
  let first_view=registry.view(app).ok_or(aluminos_scene::Error::InvalidNode)?;
  desktop.set_resizable(top,true)?;
  Ok(Self{desktop,frame:Frame::new(1024,768,4096)?,top,registry,app,first_view,reopened:false,keys:0,releases:0,held:[false;2],gestures:0,pointer_held:false,invalid:false})
 }
 pub fn render(&mut self)->&Frame {self.desktop.render(&mut self.frame);&self.frame}
 pub fn pointer_settled(&self)->bool {
  !self.invalid && self.gestures==2 && !self.pointer_held
   && self.desktop.pointer()==Some(Point{x:620,y:335})
   && self.desktop.bounds(self.top)==Some(Rect{x:568,y:320,width:300,height:220})
 }
 pub fn complete(&self)->bool {
  !self.invalid && self.reopened && self.registry.view(self.app).is_some_and(|v|v!=self.first_view) && self.keys==2 && self.releases==2 && self.held==[false,false] && self.gestures==2 && !self.pointer_held
   && self.desktop.pointer()==Some(Point{x:620,y:335})
   && self.desktop.position(self.top)==Some(Point{x:568,y:320})
   && self.desktop.bounds(self.top)==Some(Rect{x:568,y:320,width:300,height:220})
   && self.desktop.focused()==Some(self.top)
 }
}
impl InputSink for State {
 fn batch(&mut self,events:&[Event]) {
  self.desktop.batch(events);
  for event in events {match *event {
   Event::Resynchronize=>{self.invalid=true;}
   Event::Button{button:aluminos_input::Button::Primary,pressed}=>{
    if pressed {if self.pointer_held||self.gestures>=2 {self.invalid=true;}self.pointer_held=true;}
    else {
     if !self.pointer_held||self.gestures>=2 {self.invalid=true;}
     let expected=if self.gestures==0 {Rect{x:568,y:320,width:420,height:300}} else {Rect{x:568,y:320,width:300,height:220}};
     if self.desktop.bounds(self.top)!=Some(expected) {self.invalid=true;}
     self.pointer_held=false;self.gestures=self.gestures.saturating_add(1);
    }
   }
   Event::Key{key:Key::Us(c),state} if c=='a'||c=='b'=>{
    let i=usize::from(c=='b');
    if c=='b' && state==KeyState::Pressed && self.releases==1 && !self.invalid {
     let result=self.registry.reopen(&mut self.desktop,self.app).and_then(|_| {
      self.top=self.registry.window(self.app).ok_or(aluminos_scene::Error::InvalidNode)?;
      self.desktop.set_resizable(self.top,true)
     });
     if result.is_err() {self.invalid=true;}else{self.reopened=true;}
    }
    match state {
     KeyState::Pressed=>{if (self.gestures!=2||self.pointer_held)||self.releases!=i||self.held[i]||self.keys!=i||self.desktop.focused()!=Some(self.top){self.invalid=true;}self.held[i]=true;self.keys+=1;}
     KeyState::Released=>{if !self.held[i]||self.releases!=i||self.keys!=i+1{self.invalid=true;}self.held[i]=false;self.releases+=1;}
     KeyState::Repeat=>{self.invalid=true;}
    }
    if c=='a' && state==KeyState::Released && !self.invalid {
     let result=self.registry.begin_close(self.app).and_then(|token|self.registry.finish_close(&mut self.desktop,token,true));
     if result!=Ok(true) || self.desktop.focused().is_none() {self.invalid=true;}
    }
   }
   _=>{}
  }}
 }
}

#[cfg(not(test))]
mod native {
 use super::*;
 use alloc::boxed::Box;
 use aluminos_acpi::host::{Host,InterruptState};
 use aluminos_input::InputSource;
 use crate::{acpi_host::BootstrapHost,input_device::NativeInput};
 #[derive(Debug)]
 pub enum Error { Capabilities, Allocation, Display, Input(aluminos_input::Error), Firmware, Serial, Timeout }
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Input(error) => write!(f, "input device: {error:?}"),
            error => write!(f, "{error:?}"),
        }
    }
}
 struct Mask<'a>{host:&'a BootstrapHost, token:Option<InterruptState>}
 impl<'a> Mask<'a>{fn new(host:&'a BootstrapHost)->Self{Self{host,token:Some(host.disable_interrupts())}}}
 impl Drop for Mask<'_>{fn drop(&mut self){self.host.restore_interrupts(self.token.take().expect("owned IRQ mask"));}}
 /// Permanent system scene/frame, same foreground thread as device/Host owners.
 /// No synthetic guest events: the harness injects through actual PCI devices.
 pub fn run(host:&BootstrapHost,devices:&mut [NativeInput],display:&mut dyn aluminos_display::Display,serial:&mut impl core::fmt::Write)->Result<(),Error>{
  if devices.len()!=2 || devices.iter().filter(|d|d.capabilities().keyboard).count()!=1
   || devices.iter().filter(|d|d.capabilities().absolute_pointer).count()!=1 {return Err(Error::Capabilities);}
  let mut state={let _mask=Mask::new(host);Box::new(State::new().map_err(|_|Error::Allocation)?)};
  {let _mask=Mask::new(host);display.present(state.render()).map_err(|_|Error::Display)?;}
  writeln!(serial,"AluminOS: INPUT ready keyboard=1 pointer=1").map_err(|_|Error::Serial)?;
  let deadline=host.now_ns().saturating_add(60_000_000_000);
  let mut settled=false;
  loop {
   let mut received=0;
   for device in devices.iter_mut(){received+=device.poll(256,&mut *state).map_err(Error::Input)?;}
   if received!=0 {let _mask=Mask::new(host);display.present(state.render()).map_err(|_|Error::Display)?;}
   if !settled && state.pointer_settled() {
    settled=true;
    writeln!(serial,"AluminOS: input pointer settled").map_err(|_|Error::Serial)?;
   }
   if state.complete(){
    writeln!(serial,"AluminOS: INPUT result keys=ab pointer=620,335 window=568,320 size=300x220").map_err(|_|Error::Serial)?;
    return Ok(());
   }
   host.dispatch().map_err(|_|Error::Firmware)?;
   if host.now_ns()>=deadline {return Err(Error::Timeout);}
   host.stall_us(50);
  }
 }
}
#[cfg(not(test))]
pub use native::run;
