//! Owner-only shell bridge. Scalars cross ordinary native calls, never a protocol.
use crate::browser_owner::shell_owner;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct WifiNetwork {
    ssid: [u8; 32],
    length: u8,
    bssid: [u8; 6],
    channel: u8,
    personal: u8,
}
pub(crate) struct WifiRequest {
    pub bssid: [u8; 6],
    pub profile: aluminos_network::wifi::PersonalProfile,
}
static WIFI_REQUEST: spin::Mutex<Option<WifiRequest>> = spin::Mutex::new(None);
pub(crate) fn take_wifi_request() -> Option<WifiRequest> { WIFI_REQUEST.lock().take() }

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_wifi_connect_v1(index: u32, password: *const u8, length: usize) -> u32 {
    shell_owner().assert_owner();
    if password.is_null() || !(8..=64).contains(&length) { return 0; }
    let Some(net) = WIFI_NETWORKS.get().and_then(|nets| nets.get(index as usize)) else { return 0 };
    if net.personal == 0 { return 0; }
    // The shell binding lends a live immutable UTF-8 string for this call.
    let password = unsafe { core::slice::from_raw_parts(password, length) };
    let Ok(profile) = aluminos_network::wifi::PersonalProfile::new(&net.ssid[..usize::from(net.length)], password) else { return 0 };
    let mut request = WIFI_REQUEST.lock();
    if request.is_some() { return 0; }
    *request = Some(WifiRequest { bssid: net.bssid, profile });
    1
}

pub(crate) fn autoconnect(profile: aluminos_network::wifi::PersonalProfile) {
    if let Some(network) = WIFI_NETWORKS.get().and_then(|networks| networks.iter().find(|net|
        net.personal != 0 && &net.ssid[..usize::from(net.length)] == profile.ssid())) {
        *WIFI_REQUEST.lock() = Some(WifiRequest { bssid: network.bssid, profile });
    }
}

static WIFI_NETWORKS: spin::Once<alloc::vec::Vec<WifiNetwork>> = spin::Once::new();

pub fn publish_wifi_scan(networks: &[aluminos_iwlwifi::station::Bss]) {
    WIFI_NETWORKS.call_once(|| networks.iter().map(|bss| {
        let name = bss.ssid();
        let mut ssid = [0; 32];
        ssid[..name.len()].copy_from_slice(name);
        WifiNetwork { ssid, length: name.len() as u8, bssid: bss.bssid,
            channel: bss.channel, personal: u8::from(bss.wpa2_psk) }
    }).collect());
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_count_v1() -> i32 {
    shell_owner().assert_owner();
    WIFI_NETWORKS.get().map_or(-1, |networks| networks.len() as i32)
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_network_v1(index: u32) -> WifiNetwork {
    shell_owner().assert_owner();
    WIFI_NETWORKS.get().and_then(|networks| networks.get(index as usize)).copied().unwrap_or_default()
}

#[repr(C)]
pub struct Snapshot {pub revision:u64,pub focused:u64,pub output_width:u32,pub output_height:u32,pub count:u32,pub output_count:u32,pub viewport_revision:u64}
#[repr(C)]
#[derive(Default)]
pub struct Window {pub id:u64,pub view:u64,pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub application:u32,pub closing:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_snapshot_v1()->Snapshot {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{let o=s.output_info();
 let focused=s.window_registry.live().find(|(_,_,w,_,_)|Some(*w)==s.desktop.focused()).map_or(0,|(a,_,_,_,_)|a.0);
 Snapshot{revision:s.shell_revision,focused,output_width:o.width(),output_height:o.height(),count:s.window_registry.live().count() as u32,output_count:s.desktop.output_layout().outputs().len() as u32,viewport_revision:s.shell_viewport_revision}})
}
#[repr(C)]
#[derive(Default)]
pub struct Output {pub x:i32,pub y:i32,pub width:u32,pub height:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_output_v1(index:u32)->Output {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|s.desktop.output_layout().outputs().get(index as usize).map_or_else(Output::default,|r|Output{x:r.x,y:r.y,width:r.width,height:r.height}))
}
#[repr(C)]
#[derive(Default)]
pub struct DisplayOutput {pub id:u64,pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub refresh_millihz:u32,pub reserved:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_display_v1(index:u32)->DisplayOutput {
 let owner=shell_owner();owner.assert_owner();
 let geometry=aluminos_shell_output_v1(index);
 if geometry.width==0 || geometry.height==0 {return DisplayOutput::default();}
 let (id,refresh_millihz)=owner.output_timing(index as usize).unwrap_or((0,0));
 DisplayOutput{id,x:geometry.x,y:geometry.y,width:geometry.width,height:geometry.height,refresh_millihz,reserved:0}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_refresh_option_v1(output:u32, option:u32)->u32 {
    #[cfg(feature="test-browser-mesa")]
    {shell_owner().refresh_choices(output as usize).get(option as usize).copied().unwrap_or(0)}
    #[cfg(not(feature="test-browser-mesa"))]
    {let _=(output,option);0}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_refresh_select_v1(output:u32,rate:u32)->u32 {
    #[cfg(feature="test-browser-mesa")]
    {u32::from(shell_owner().request_refresh(output as usize,rate))}
    #[cfg(not(feature="test-browser-mesa"))]
    {let _=(output,rate);0}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_window_v1(index:u32)->Window {
 // Creation order is stable across compositor focus/stack changes. A sequence
 // of owner reads cannot skip/duplicate clients when a native drag raises one.
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{
  let Some((id,view,w,role,closing))=s.window_registry.live().nth(index as usize) else{return Window::default();};
  let Some(b)=s.desktop.bounds(w) else{return Window::default();};
  let application=u32::from(role==aluminos_desktop::shell::WindowRole::Application);
  #[cfg(feature="test-browser-skia")]
  let application=if s.sdl_windows.native_id(w).is_some(){2}else{application};
  Window{id:id.0,view:view.0,x:b.x,y:b.y,width:b.width,height:b.height,application,closing:u32::from(closing)}
 })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_request_sdl_close_v1(id:u64)->u32 {
    #[cfg(feature="test-browser-skia")]
    {
        let owner=shell_owner();
        owner.assert_owner();
        owner.state(|s|{
            let Some(window)=s.window_registry.window(aluminos_desktop::shell::AppWindowId(id)) else{return 0;};
            let Some(native)=s.sdl_windows.native_id(window) else{return 0;};
            crate::desktop_window::request_close(native);
            1
        })
    }
    #[cfg(not(feature="test-browser-skia"))]
    {let _=id;0}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_focus_v1(id:u64)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let window=owner.state(|s|{let (_,_,w,_,_)=s.window_registry.live().find(|(app,_,_,_,closing)|app.0==id && !closing)?;
 s.desktop.focus_window(w).ok()?;s.shell_revision=s.shell_revision.checked_add(1)?;Some(w)});
 if let Some(window)=window {owner.shell_focus_view(window);1}else{0}

}
unsafe extern "C" {
 fn aluminos_shell_v1_start_desktop(view:u64,html:*const u8,length:usize)->u32;
 fn aluminos_shell_v1_tick(view:u64);
 fn aluminos_shell_v1_configure_ready(view:u64);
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
 #[cfg(feature="test-browser-local-desktop")]
 {
  // Use the same owned native launch as the shell's application button. The
  // ordinary primary browser has no Derp installer and must remain alive.
  let result=crate::derp_native::request_root();
  crate::browser_guest::native_failure(format_args!("shell-local-desktop root={result:?}"));
  result.expect("local desktop native library startup");
 }
}
fn configure_applied(view:u64,generation:u64) {
 shell_owner().state(|s|s.configure_applied(view,generation));
 // SAFETY: completed resize on the fixed owner, live scalar identity, and the
 // state borrow has ended before requesting native display-list recording.
 unsafe {aluminos_shell_v1_configure_ready(view);}
}
static DESKTOP_READY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
pub fn desktop_ready() -> bool { DESKTOP_READY.load(core::sync::atomic::Ordering::Acquire) }
pub fn tick() {
 crate::derp_native::poll();
 // SAFETY: outer owner pump returned; no callback, mask or native borrow spans it.
 unsafe {aluminos_shell_v1_tick(2)}
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_bounds_v1(id:u64,x:i32,y:i32,width:u32,height:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let Some((_,body_height))=crate::browser_input::view_content_size(width,height) else{return 0;};
 let resize=owner.state(|s|{
  let requested=aluminos_scene::Rect{x,y,width,height};
  s.request_shell_bounds(id,requested,|bytes|owner.ensure_heap(bytes))
 });
 let Some((window,generation))=resize else{return 0;};
 crate::browser_guest::native_failure(format_args!("shell-bounds id={id} x={x} y={y} width={width} height={height}"));
 if generation!=0 {owner.shell_resize_view(window,generation,width,body_height);}1
}
/// Frontend requests are marshalled to the existing browser owner. A resize
/// changes visible window geometry only when its matching frame is adopted.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_fullscreen_v1(view:u64,enabled:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();
 if enabled>1 {return 0;}
 let resize=owner.state(|s|s.request_fullscreen(view,enabled!=0,|bytes|owner.ensure_heap(bytes)));
 let Some((window,generation,width,height))=resize else{return 0;};
 if generation!=0 {owner.shell_resize_view(window,generation,width,height);}1
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_fullscreen_state_v1(view:u64)->u32 {
 let owner=shell_owner();owner.assert_owner();owner.state(|s|u32::from(s.configured_fullscreen(view)))
}
#[derive(Clone,Copy)]
#[repr(C)]
pub struct Region {pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub target:u64}
/// # Safety
/// Owner-only C++ binder passes count initialized Region values borrowed for call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_regions_v1(view:u64,revision:u64,regions:*const Region,count:usize)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let Some(bytes)=count.checked_mul(core::mem::size_of::<Region>()).filter(|n|*n<=isize::MAX as usize) else{return 0;};
 if count!=0 && (regions.is_null() || (regions as usize)%core::mem::align_of::<Region>()!=0
  || (regions as usize).checked_add(bytes).is_none()) {return 0;}
 // SAFETY: live aligned descriptor array supplied by the same native binder;
 // checked span arithmetic prevents invalid slice sizes or wrapping addresses.
 let input=if count==0 {&[]}else{unsafe {core::slice::from_raw_parts(regions,count)}};
 if crate::browser_diagnostics::verbose_diagnostics() {
  crate::browser_guest::native_failure(format_args!("shell-regions count={count}"));
  for r in input {crate::browser_guest::native_failure(format_args!("shell-region x={} y={} width={} height={} target={}",r.x,r.y,r.width,r.height,r.target));}
 }
 let mut owned=alloc::vec::Vec::new();if owned.try_reserve_exact(count).is_err(){return 0;}
  let mut controls=alloc::vec::Vec::new();if controls.try_reserve_exact(count).is_err(){return 0;}
  for r in input {
   let rect=aluminos_scene::Rect{x:r.x,y:r.y,width:r.width,height:r.height};
   if r.target==0 {owned.push(rect);}else{controls.push((r.target,rect));}
  }
  let accepted = owner.submit_shell_frame(view,revision,owned,controls);
  if accepted && view == 2 { DESKTOP_READY.store(true,core::sync::atomic::Ordering::Release); }
  u32::from(accepted)
}

#[repr(C)]
pub struct Bytes {pub data:*const u8,pub length:usize}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_initial_url_v1()->Bytes {
 let url=crate::browser_guest::initial_url().as_bytes();Bytes{data:url.as_ptr(),length:url.len()}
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
 fn aluminos_shell_v1_interaction_focus(view:u64,active:u32)->u32;
 fn aluminos_shell_v1_dispatch_key(view:u64,key:u32,modifiers:u32,scalar:u32,repeat:u32,event:aluminos_browser_interaction::KeyEvent)->u32;
 fn aluminos_shell_v1_resize(view:u64,width:u32,height:u32)->u32;
}
pub fn dispatch(owner:&crate::browser_owner::BrowserOwner,command:crate::browser_input::Command)->Option<Result<crate::browser_input::Dispatch,u32>> {
 use crate::browser_input::{Command,Dispatch};
 let (surface,command)=match command {
  Command::SurfacePointer{view,configure,kind,x,y,button,buttons,modifiers,dx,dy}=>(Some(view),Command::ViewPointer{window:None,configure,kind,x,y,button,buttons,modifiers,dx,dy}),
  Command::SurfaceFocus{view,active}=>(Some(view),Command::ViewFocus{window:None,active}),
  Command::SurfaceKey{view,key,state,modifiers}=>(Some(view),Command::ViewKey{window:None,key,state,modifiers}),
  command=>(None,command),
 };
 let window=match command {Command::ViewPointer{window,..}|Command::ViewKey{window,..}|Command::ViewFocus{window,..}=>window,Command::ViewResize{window,..}=>Some(window),_=>return None};
 let view=owner.state(|s| if let Some(view)=surface {s.accepts_view(view).then_some(view)}else{match window {Some(window)=>s.window_registry.live().find(|(_,_,w,_,closing)|*w==window && !closing).map(|(_,v,_,_,_)|v.0),None=>s.shell_view}});
 let Some(view)=view else{return Some(Ok(Dispatch::Rejected(2)));};
 // A down/move/wheel measured against a retained pre-resize frame cannot
 // target the newly configured document. Releases/leave still drain held input.
 if !crate::browser_input::pointer_matches_configure(command,owner.state(|s|s.applied_configure(view))) {
  return Some(Ok(Dispatch::Rejected(2)));
 }
 if view==1 {
  let legacy=match command {
   Command::ViewPointer{kind:kind @ (4|6),x,y,buttons,modifiers,dx,dy,..}=>Command::Wheel{precise:kind==6,x,y,buttons,modifiers,dx,dy},
   Command::ViewPointer{kind,x,y,button,buttons,modifiers,..}=>Command::Pointer{kind,x,y,button,buttons,modifiers},
   Command::ViewKey{key,state,modifiers,..}=>Command::Key{key,state,modifiers},
   Command::ViewFocus{active,..}=>Command::Focus(active),
   Command::ViewResize{width,height,..}=>Command::Resize{width,height},_=>unreachable!()};
  let result=crate::browser_input::dispatch(legacy);
  if matches!(result,Ok(Dispatch::Completed)) {
   if let Command::ViewResize{generation,..}=command {configure_applied(view,generation);}
  }
  return Some(result);
 }
 // SAFETY: fixed engine owner, no state/desktop/input borrow or outer mask;
 // numeric native identities are live and all event values are bounded by seat.
 let status=unsafe {match command {
  Command::ViewPointer{kind,x,y,button,buttons,modifiers,dx,dy,..}=>aluminos_shell_v1_pointer(view,kind,x,y,button,buttons,modifiers,dx,dy),
  Command::ViewFocus{active,..}=>aluminos_shell_v1_interaction_focus(view,u32::from(active)),
  Command::ViewKey{key,state,modifiers,..}=>{
   let (kind,label)=crate::browser_input::system_key(key);
   let (_,key,encoded,scalar,repeat)=crate::browser_input::view_key_event(key,state,modifiers);
   aluminos_shell_v1_dispatch_key(view,key,encoded,scalar,repeat,aluminos_browser_interaction::KeyEvent{key:kind,us_label:label,pressed:u32::from(state!=aluminos_input::KeyState::Released),modifiers})
  },
  Command::ViewResize{width,height,..}=>aluminos_shell_v1_resize(view,width,height),_=>unreachable!()}};
 if status==0 {
  if let Command::ViewResize{generation,..}=command {configure_applied(view,generation);}
 }
 Some(crate::browser_input::view_disposition(command,status))
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_new_browser_v1()->Window {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{
  let o=aluminos_desktop::shell::active_output(&s.desktop);let width=o.width.saturating_sub(96).min(800);let height=o.height.saturating_sub(120).min(560);
  let Ok(bounds)=aluminos_desktop::shell::fit_on_output(aluminos_scene::Rect{x:o.x.saturating_add(48),y:o.y.saturating_add(72),width,height},o) else{return Window::default();};
  let Ok(id)=s.window_registry.create(&mut s.desktop,aluminos_desktop::shell::WindowRole::Browser,bounds,aluminos_scene::Color::rgba(255,255,255,255)) else{return Window::default();};
  let window=s.window_registry.window(id).expect("new window");s.desktop.set_resizable(window,true).expect("new window resize");
  let view=s.window_registry.view(id).expect("new view");s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision");
  crate::browser_guest::native_failure(format_args!("shell-created id={} view={}",id.0,view.0));
  Window{id:id.0,view:view.0,x:bounds.x,y:bounds.y,width:bounds.width,height:bounds.height,application:0,closing:0}
 })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_begin_browser_close_v1(id:u64)->u64 {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{
  let Some((_,view,_,role,closing))=s.window_registry.live().find(|(app,..)|app.0==id) else{return 0;};
  if closing || view.0==1 || role!=aluminos_desktop::shell::WindowRole::Browser {return 0;}
  let Ok(token)=s.window_registry.begin_close(aluminos_desktop::shell::AppWindowId(id)) else{return 0;};
  s.shell_browser_closes.push((view.0,token));s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision");view.0
 })
}
/// Called by the owner embedding only after its stopped FIFO barrier, or a
/// factory rejection which created no producer (argument/immutable-resource error).
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_finish_browser_close_v1(view:u64,proof:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();if !matches!(proof,1|2){return 0;}
 let done=owner.state(|s|{
  let Some(index)=s.shell_browser_closes.iter().position(|(v,_)|*v==view) else{return false;};
  let (_,token)=s.shell_browser_closes[index];
  if s.window_registry.finish_close(&mut s.desktop,token,true)!=Ok(true) {return false;}
  s.retire_configures();
  s.shell_browser_closes.remove(index);s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision");
  true
 });
 if done {owner.composition_changed();crate::browser_guest::native_failure(format_args!("shell-closed view={view} proof={proof}"));}u32::from(done)

}

/// UI names the application role; native policy owns its root target and view.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_open_application_v1(application:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let accepted=match application {
     1=>crate::derp_native::request_root().is_ok(),
     #[cfg(feature="test-browser-skia")]
     3=>crate::desktop_window::launch_vkquake(&[]),
     #[cfg(feature="test-browser-skia")]
     4=>crate::desktop_window::launch_camera(),
     _=>false,
 };
 crate::browser_guest::native_failure(format_args!("shell-application kind={application} accepted={accepted}"));
 u32::from(accepted)
}

/// Allocate one local-coordinate decoration producer for a registered window.
/// The engine and executable code remain shared with the desktop shell.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_decoration_v1(id:u64)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s| {
        let Some(window)=s.window_registry.window(aluminos_desktop::shell::AppWindowId(id)) else{return 0;};
        if let Some((&view,_))=s.decoration_views.iter().find(|(_,w)|**w==window) {return view;}
        if s.desktop.set_resizable(window,true).is_err() {return 0;}
        let Ok(view)=s.window_registry.allocate_surface_view() else{return 0;};
        s.decoration_views.insert(view.0,window);
        view.0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_decoration_configured_v1(view:u64,width:u32,height:u32) {
    let owner=shell_owner();owner.assert_owner();
    if owner.state(|s|s.decoration_configured(view,width,height).expect("live decoration configure")) {
        // SAFETY: owner-thread view is live and has accepted this viewport.
        unsafe {aluminos_shell_v1_configure_ready(view);}
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_decoration_revision_v1(view:u64)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s|s.applied_configure(view))
}

/// Allocate a transient with coordinates local to its owning producer. The
/// compositor alone applies the window origin and constrains it to the output.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_v1(parent:u64,x:i32,y:i32,width:u32,height:u32)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s| {
        use aluminos_desktop::PopupParent;
        let (parent,y)=if s.shell_view==Some(parent) {(PopupParent::Desktop,y)}
        else if s.desktop.popup_bounds(parent).is_some() {(PopupParent::Surface(parent),y)}
        else if let Some(w)=s.decoration_views.get(&parent) {(PopupParent::Window(*w),y)}
        else if let Some((_,_,w,_,_))=s.window_registry.live().find(|(_,v,_,_,closing)|v.0==parent && !closing) {
            let Some(y)=y.checked_add(36) else{return 0;};(PopupParent::Window(w),y)
        } else {return 0;};
        if let PopupParent::Window(w)=parent {if s.desktop.focused()!=Some(w) && s.desktop.focus_window(w).is_err() {return 0;}}
        let Ok(view)=s.window_registry.allocate_surface_view() else{return 0;};
        let anchor=aluminos_scene::Rect{x,y,width:0,height:0};
        if s.desktop.open_popup(view.0,parent,anchor,width,height,1).is_err() {return 0;}
        view.0
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_alive_v1(view:u64)->u32 {
    let owner=shell_owner();owner.assert_owner();u32::from(owner.state(|s|s.desktop.popup_bounds(view).is_some()))
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_close_v1(view:u64)->u32 {
    let owner=shell_owner();owner.assert_owner();
    let closed=owner.state(|s|s.desktop.dismiss_popup(view).expect("owned popup"));
    if closed {owner.composition_changed();}u32::from(closed)
}

/// UI has constructed its menu DOM. Only subsequent display-list captures may
/// publish it; already-recorded blank/about:blank frames keep their old token.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_ready_v1(view:u64)->u32 {
    let owner=shell_owner();owner.assert_owner();u32::from(owner.state(|s|s.desktop.ready_popup(view)))
}
