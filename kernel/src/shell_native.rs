//! Owner-only shell bridge. Scalars cross ordinary native calls, never a protocol.
use crate::browser_owner::shell_owner;
#[repr(C)]
pub struct Snapshot {pub revision:u64,pub output_width:u32,pub output_height:u32,pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub focused:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_snapshot_v1()->Snapshot {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{let b=s.desktop.bounds(s.browser_window()).expect("live browser window");let o=s.output_info();
 Snapshot{revision:s.shell_revision,output_width:o.width(),output_height:o.height(),x:b.x,y:b.y,width:b.width,height:b.height,focused:u32::from(s.desktop.focused()==Some(s.browser_window()))}})
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_focus_v1(id:u64)->u32 {
 let owner=shell_owner();owner.assert_owner();
 if id!=1{return 0;}
 let window=owner.state(|s|{let w=s.browser_window();s.desktop.focus_window(w).ok()?;s.shell_revision=s.shell_revision.checked_add(1)?;Some(w)});
 let Some(window)=window else{return 0;};
 owner.shell_focus_view(window);1
}
unsafe extern "C" {
 fn aluminos_shell_v1_start_desktop(view:u64,html:*const u8,length:usize)->u32;
 fn aluminos_shell_v1_tick(view:u64);
}
pub fn start() {
 let owner=shell_owner();owner.assert_owner();
 crate::derp_native::initialize().expect("native application services");
 owner.attach_shell(2);
 let html=include_bytes!(env!("ALUMINOS_SHELL_HTML"));
 // SAFETY: authenticated engine owner after ordinary startup, no native borrow;
 // immutable image-lifetime HTML and a fresh view identity.
 let status=unsafe {aluminos_shell_v1_start_desktop(2,html.as_ptr(),html.len())};
 crate::browser_guest::native_failure(format_args!("shell-start status={status}"));
 assert_eq!(status,0,"shell view startup");
}
pub fn tick() {
 crate::derp_native::poll();
 // SAFETY: outer owner pump returned; no callback, mask or native borrow spans it.
 unsafe {aluminos_shell_v1_tick(2)}
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_bounds_v1(id:u64,x:i32,y:i32,width:u32,height:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();if id!=1{return 0;}
 let resize=owner.state(|s|{
  let w=s.browser_window();let old=s.desktop.bounds(w)?;
  s.desktop.set_bounds(w,aluminos_scene::Rect{x,y,width,height}).ok()?;
  s.shell_revision=s.shell_revision.checked_add(1)?;
  Some((old.width!=width||old.height!=height,width,height-36))
 });
 let Some((changed,width,height))=resize else{return 0;};
 crate::browser_guest::native_failure(format_args!("shell-bounds id={id} x={x} y={y} width={width} height={}",height+36));
 if changed {owner.shell_resize_command(width,height);}1
}
#[derive(Clone,Copy)]
#[repr(C)]
pub struct Region {pub x:i32,pub y:i32,pub width:u32,pub height:u32}
/// # Safety
/// Owner-only C++ binder passes count initialized Region values borrowed for call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_regions_v1(regions:*const Region,count:usize)->u32 {
 let owner=shell_owner();owner.assert_owner();if count>64 || (count!=0 && regions.is_null()){return 0;}
 // SAFETY: bounded live descriptor array supplied by the same native binder.
 let input=if count==0 {&[]}else{unsafe {core::slice::from_raw_parts(regions,count)}};
 crate::browser_guest::native_failure(format_args!("shell-regions count={count}"));
 for r in input {crate::browser_guest::native_failure(format_args!("shell-region x={} y={} width={} height={}",r.x,r.y,r.width,r.height));}
 owner.state(|s|{let regions=input.iter().map(|r|aluminos_scene::Rect{x:r.x,y:r.y,width:r.width,height:r.height}).collect();
  u32::from(s.desktop.set_shell_interactive_regions(regions).is_ok())})
}

#[repr(C)]
pub struct Bytes {pub data:*const u8,pub length:usize}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_initial_url_v1()->Bytes {
 let url=crate::browser_guest::INITIAL_URL.as_bytes();Bytes{data:url.as_ptr(),length:url.len()}
}
/// # Safety
/// Always consumes one valid static owner-task capture from the C++ embedding.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_schedule_retirement_v1(task:aluminos_browser_runtime::BrowserTask)->u32 {
 let owner=shell_owner();owner.assert_owner();
 // SAFETY: capture ownership/lifetime forwarded from the trusted UI embedding.
 match unsafe {owner.try_enqueue(task)} {
  Ok(())=>1,
  Err(task)=>{
   let _mask=owner.irq_mask();
   // SAFETY: rejected task stayed caller-owned; destroy exactly once on owner,
   // outside any State/Desktop borrow, under the ordinary native allocator mask.
   unsafe {task.destroy.expect("retirement destructor")(task.capture)};0
  }
 }
}

unsafe extern "C" {
 fn aluminos_shell_v1_pointer(view:u64,kind:u32,x:i32,y:i32,button:u32,buttons:u32,modifiers:u32,dx:i32,dy:i32)->u32;
 fn aluminos_shell_v1_key(view:u64,down:u32,key:u32,modifiers:u32,scalar:u32,repeat:u32)->u32;
 fn aluminos_shell_v1_resize(view:u64,width:u32,height:u32)->u32;
}
fn scalar(key:aluminos_input::Key,modifiers:u32)->u32 {
 if modifiers&(4|8|16)!=0{return 0;}
 let aluminos_input::Key::Us(c)=key else{return 0;};let shift=modifiers&1!=0;
 if c.is_ascii_alphabetic(){return if shift^(modifiers&2!=0){c.to_ascii_uppercase()as u32}else{c as u32};}
 if !shift{return c as u32;}
 let plain = r#"`1234567890-=[]\;',./"#; let shifted = r#"~!@#$%^&*()_+{}|:"<>?"#;
 plain.chars().position(|p|p==c).and_then(|i|shifted.chars().nth(i)).unwrap_or(c) as u32
}
pub fn dispatch(owner:&crate::browser_owner::BrowserOwner,command:crate::browser_input::Command)->Option<Result<crate::browser_input::Dispatch,u32>> {
 use crate::browser_input::{Command,Dispatch};
 let window=match command {Command::ViewPointer{window,..}|Command::ViewKey{window,..}=>window,Command::ViewResize{window,..}=>Some(window),_=>return None};
 let view=owner.state(|s| match window {Some(window)=>s.window_registry.live().find(|(_,_,w,_,_)|*w==window).map(|(_,v,_,_,_)|v.0),None=>s.shell_view});
 let Some(view)=view else{return Some(Ok(Dispatch::Completed));};
 if view==1 {
  let legacy=match command {
   Command::ViewPointer{kind:4,x,y,buttons,modifiers,dx,dy,..}=>Command::Wheel{x,y,buttons,modifiers,dx,dy},
   Command::ViewPointer{kind,x,y,button,buttons,modifiers,..}=>Command::Pointer{kind,x,y,button,buttons,modifiers},
   Command::ViewKey{key,state,modifiers,..}=>Command::Key{key,state,modifiers},
   Command::ViewResize{width,height,..}=>Command::Resize{width,height},_=>unreachable!()};
  return Some(crate::browser_input::dispatch(legacy));
 }
 // SAFETY: fixed engine owner, no state/desktop/input borrow or outer mask;
 // numeric native identities are live and all event values are bounded by seat.
 let status=unsafe {match command {
  Command::ViewPointer{kind,x,y,button,buttons,modifiers,dx,dy,..}=>aluminos_shell_v1_pointer(view,kind,x,y,button,buttons,modifiers,dx,dy),
  Command::ViewKey{key,state,modifiers,..}=>aluminos_shell_v1_key(view,u32::from(state!=aluminos_input::KeyState::Released),crate::browser_input::browser_key(key),crate::browser_input::browser_modifiers(modifiers),if state!=aluminos_input::KeyState::Released{scalar(key,modifiers)}else{0},u32::from(state==aluminos_input::KeyState::Repeat)),
  Command::ViewResize{width,height,..}=>aluminos_shell_v1_resize(view,width,height),_=>unreachable!()}};
 Some(crate::browser_input::view_disposition(command,status))
}

/// UI names the application role; native policy owns its root target and view.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_open_application_v1(application:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();if application!=1{return 0;}
 let accepted=crate::derp_native::request_root().is_ok();
 crate::browser_guest::native_failure(format_args!("shell-application kind={application} accepted={accepted}"));
 u32::from(accepted)
}
