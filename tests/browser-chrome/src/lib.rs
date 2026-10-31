extern crate alloc;
#[path="../../../kernel/src/browser_chrome.rs"]
mod chrome;
#[cfg(test)]
mod tests {
 use super::chrome::*;
 use aluminos_interaction::{Interaction,ClientId,ClipboardCommand};
 use aluminos_input::{Key,KeyState};
 fn key(c:&mut Chrome,i:&mut Interaction,k:Key)->Option<Action> {
  let result=c.key(i,k,KeyState::Pressed).unwrap();
  c.key(i,k,KeyState::Released).unwrap(); result
 }
 #[test] fn owned_focus_composition_clipboard_and_navigation() {
  let mut i=Interaction::new();let dom=i.focus(Some(ClientId(1))).unwrap().session.unwrap();
  i.command(dom,ClipboardCommand::Copy{selection:"https://aluminos.test/browser".into()}).unwrap();
  // Real caller deactivates DOM before native focus.
  i.focus(None).unwrap();
  let mut c=Chrome::new("https://aluminos.test/browser");c.focus(&mut i).unwrap();
  assert!(!i.is_current(dom));
  key(&mut c,&mut i,Key::LeftControl); // complete tap, then actual held chord
  c.key(&mut i,Key::LeftControl,KeyState::Pressed).unwrap();
  key(&mut c,&mut i,Key::Us(' '));
  c.key(&mut i,Key::LeftControl,KeyState::Released).unwrap();
  for ch in "nihao".chars(){key(&mut c,&mut i,Key::Us(ch));}
  assert_eq!(c.display().text,"https://aluminos.test/browser");
  assert_eq!(c.display().preedit.unwrap().text,"nihao");
  key(&mut c,&mut i,Key::Us(' '));assert_eq!(c.display().text,"你好");
  assert!(key(&mut c,&mut i,Key::Enter).is_none());assert!(c.invalid());
  c.key(&mut i,Key::LeftControl,KeyState::Pressed).unwrap();
  key(&mut c,&mut i,Key::Us('a'));key(&mut c,&mut i,Key::Us('v'));
  key(&mut c,&mut i,Key::Us(' ')); // switch back to Latin
  c.key(&mut i,Key::LeftControl,KeyState::Released).unwrap();
  assert_eq!(key(&mut c,&mut i,Key::Enter),Some(Action::Navigate("https://aluminos.test/browser".into())));
  c.blur(&mut i).unwrap();assert!(!c.focused());
  let s=i.focus(Some(ClientId(2))).unwrap().session.unwrap();
  assert_eq!(i.command(s,ClipboardCommand::Paste).unwrap()[0].action,aluminos_interaction::Action::InsertText("https://aluminos.test/browser".into()));
 }
 #[test] fn modifier_observation_and_escape_leave_owned_text() {
  let mut c=Chrome::new("https://aluminos.test/browser");let mut i=Interaction::new();
  c.key(&mut i,Key::LeftControl,KeyState::Pressed).unwrap();
  c.focus(&mut i).unwrap();
  c.key(&mut i,Key::LeftControl,KeyState::Released).unwrap();
  key(&mut c,&mut i,Key::Us('n'));assert_eq!(c.display().text,"n");
  assert_eq!(key(&mut c,&mut i,Key::Escape),Some(Action::Close));
 }
 #[test] fn long_owned_address_is_navigable_without_an_8192_byte_policy_cap() {
  let url=String::from("https://example.org/")+&"a".repeat(9000);
  let mut c=Chrome::new(&url);let mut interaction=Interaction::new();c.focus(&mut interaction).unwrap();
  assert_eq!(key(&mut c,&mut interaction,Key::Enter),Some(Action::Navigate(url)));
  assert!(!c.invalid());
 }
 #[test] fn real_title_surface_is_bounded_and_below_pointer() {
  use aluminos_scene::{Frame,Rect,Color};use aluminos_input::{InputSink,Event,Axis};
  let font=aluminos_font::Font::embedded().unwrap();let c=Chrome::new("https://aluminos.test/browser");
  let image=c.frame(&font,864).unwrap();assert_eq!((image.width(),image.height()),(864,24));
  assert!(image.bytes().chunks_exact(4).any(|p|p[0]<100&&p[1]<100&&p[2]<100));
  let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();
  let w=d.add_window(Rect{x:32,y:32,width:960,height:704},Color::rgba(240,240,240,255)).unwrap();
  d.set_title_content(w,image.freeze().unwrap()).unwrap();
  assert!(d.set_title_content(w,Frame::new(865,24,3460).unwrap().freeze().unwrap()).is_err());
  d.batch(&[Event::Absolute{axis:Axis::X,position:((100u32*65535+511)/1023)as u16},Event::Absolute{axis:Axis::Y,position:((45u32*65535+383)/767)as u16}]);
  let mut output=Frame::new(1024,768,4096).unwrap();d.render(&mut output);
  let at=|x:usize,y:usize|&output.bytes()[y*4096+x*4..y*4096+x*4+4];
  assert_eq!(at(40,40),[60,86,140,255]);assert_eq!(at(100,45),[0,0,0,255]);
  assert_eq!(at(100,75),[240,240,240,255]);
 }

}
