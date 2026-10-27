//! Native URL editor. Its caller deactivates the DOM frontend before focus and
//! completes native blur before reactivating it. No foreign calls occur here.
use alloc::{format,string::String};
use aluminos_input::{Event,Key,KeyState};
use aluminos_interaction::{ClientId,Interaction};
use aluminos_scene::{Color,Frame,Rect};
use aluminos_text::{Display,Editor,TextInput};
#[derive(Debug,PartialEq,Eq)]
pub enum Action { Close, Navigate(String) }
pub struct Chrome {editor:Editor,input:TextInput,focused:bool,invalid:bool}
impl Chrome {
 pub fn new(url:&str)->Self {
  // Native namespace; the pinned DOM consumer uses nonnegative signed Node IDs.
  Self {editor:Editor::new(ClientId(u64::MAX),String::from(url)),input:TextInput::new(),focused:false,invalid:false}
 }
 pub fn focused(&self)->bool {self.focused}
 pub fn invalid(&self)->bool {self.invalid}
 pub fn reject(&mut self) {self.invalid=true;}
 pub fn display(&self)->Display<'_> {self.editor.display()}
 pub fn focus(&mut self,i:&mut Interaction)->Result<(),aluminos_text::Error> {
  if !self.focused {self.input.focus(i,None,Some(&mut self.editor))?;self.focused=true;}
  let n=self.editor.display().text.len();self.editor.select(i,0,n)?;self.invalid=false;Ok(())
 }
 pub fn blur(&mut self,i:&mut Interaction)->Result<(),aluminos_text::Error> {
  if self.focused {self.input.focus(i,Some(&mut self.editor),None)?;self.focused=false;}
  Ok(())
 }
 /// Feed every key, even while DOM owns focus, to preserve the seat modifiers.
 pub fn key(&mut self,i:&mut Interaction,key:Key,state:KeyState)->Result<Option<Action>,aluminos_text::Error> {
  let had_preedit=self.editor.display().preedit.is_some();
  self.input.handle(i,self.focused.then_some(&mut self.editor),Event::Key{key,state})?;
  if !self.focused || state!=KeyState::Pressed {return Ok(None);}
  self.invalid=false;
  if key==Key::Escape && !had_preedit {return Ok(Some(Action::Close));}
  if key==Key::Enter {
   let text=self.editor.display().text;
   if text.len()>8192 || !text.starts_with("https://") || text.len()<=8 || text.chars().any(|c|c.is_control()||c.is_whitespace()) {
    self.invalid=true;return Ok(None);
   }
   return Ok(Some(Action::Navigate(String::from(text))));
  }
  Ok(None)
 }
 pub fn frame(&self,font:&aluminos_font::Font,width:u32)->Result<Frame,()> {
  let d=self.display();
  let (text,caret,preedit)=if let Some(p)=d.preedit {
   let end=p.replacement.start+p.text.len();
   (format!("{}{}{}",&d.text[..p.replacement.start],p.text,&d.text[p.replacement.end..]),end,Some(p.replacement.start..end))
  }else{(String::from(d.text),d.caret,None)};
  let mut line=font.draw_line(&text,16,Color::rgba(20,24,32,255),width).map_err(|_|())?;
  if self.focused && preedit.is_none() && !d.selection.is_empty() {
   if let Some(r)=line.metrics.range_rect(d.selection) {pixels(&mut line.frame,r,|p|{
    let a=u32::from(p[3]);for (c,bg) in [164,193,235].into_iter().enumerate(){p[c]=(u32::from(p[c])+bg*(255-a)/255)as u8;}p[3]=255;
   });}
  }
  if let Some(range)=preedit {if let Some(r)=line.metrics.underline_rect(range){pixels(&mut line.frame,r,|p|p.copy_from_slice(&[40,80,180,255]));}}
  if self.focused {if let Some(x)=line.metrics.caret_x(caret){let h=line.frame.height();pixels(&mut line.frame,Rect{x,y:0,width:2,height:h},|p|p.copy_from_slice(&[0,0,0,255]));}}
  let mut output=Frame::new(width,24,width as usize*4).map_err(|_|())?;
  let bg=if self.invalid {[255,220,220]}else{[255,255,255]};
  for y in 0..24usize {for x in 0..width as usize {
   let n=y*output.stride()+x*4;let mut p=[bg[0],bg[1],bg[2],255];
   if y<(line.frame.height()as usize) {
    let from=y*line.frame.stride()+x*4;let src=&line.frame.bytes()[from..from+4];
    for c in 0..3 {p[c]=(u32::from(src[c])+u32::from(bg[c])*(255-u32::from(src[3]))/255)as u8;}
   }
   output.bytes_mut()[n..n+4].copy_from_slice(&p);
  }}
  Ok(output)
 }
}
fn pixels(frame:&mut Frame,r:Rect,mut f:impl FnMut(&mut[u8])) {
 let x0=i64::from(r.x).max(0);let y0=i64::from(r.y).max(0);
 let x1=(i64::from(r.x)+i64::from(r.width)).min(i64::from(frame.width()));
 let y1=(i64::from(r.y)+i64::from(r.height)).min(i64::from(frame.height()));
 for y in y0..y1 {for x in x0..x1 {let n=y as usize*frame.stride()+x as usize*4;f(&mut frame.bytes_mut()[n..n+4]);}}
}
