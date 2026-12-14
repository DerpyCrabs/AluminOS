//! Native seat routing. Commands are owned scalars; callers dispatch them only
//! after releasing the desktop/service borrow and the allocator mask.
use alloc::{collections::VecDeque, vec::Vec};
use aluminos_desktop::{Desktop, WindowId, shell::Registry, switching::{WindowSwitch, Outcome, PARTICIPANTS}};
use aluminos_input::{Button, Event, InputSink, Key, KeyState};

/// Desktop ignores key events; browser paints and preedit updates publish their
/// own changed frames. Pointer/focus/resize/loss reports retain shell redraws.
pub fn shell_redraw(events: &[Event]) -> bool {
    events.iter().any(|event| !matches!(event, Event::Key { .. } | Event::Scroll { .. } | Event::ScrollPrecise { .. }))
}

/// System shutdown is a seat command, independent of the focused web surface.
pub fn requests_shutdown(command:Command)->bool {
    matches!(command,Command::Key{key:Key::Delete,state:KeyState::Pressed,modifiers}
        |Command::ViewKey{key:Key::Delete,state:KeyState::Pressed,modifiers,..}
        |Command::SurfaceKey{key:Key::Delete,state:KeyState::Pressed,modifiers,..}
        if modifiers & 12 == 12)
}

pub fn requests_usb_write_watch(command:Command)->bool {
    matches!(command,Command::Key{key:Key::Function(11),state:KeyState::Pressed,modifiers}
        |Command::ViewKey{key:Key::Function(11),state:KeyState::Pressed,modifiers,..}
        |Command::SurfaceKey{key:Key::Function(11),state:KeyState::Pressed,modifiers,..}
        if modifiers & 12 == 12)
}

pub fn requests_usb_timeout_probe(command:Command)->bool {
    matches!(command,Command::Key{key:Key::Function(12),state:KeyState::Pressed,modifiers}
        |Command::ViewKey{key:Key::Function(12),state:KeyState::Pressed,modifiers,..}
        |Command::SurfaceKey{key:Key::Function(12),state:KeyState::Pressed,modifiers,..}
        if modifiers & 12 == 12)
}

pub fn requests_usb_reconnect(command:Command)->bool {
    matches!(command,Command::Key{key:Key::Function(10),state:KeyState::Pressed,modifiers}
        |Command::ViewKey{key:Key::Function(10),state:KeyState::Pressed,modifiers,..}
        |Command::SurfaceKey{key:Key::Function(10),state:KeyState::Pressed,modifiers,..}
        if modifiers & 12 == 12)
}

pub fn requests_usb_watch(command:Command)->bool {
    matches!(command,Command::Key{key:Key::Function(9),state:KeyState::Pressed,modifiers}
        |Command::ViewKey{key:Key::Function(9),state:KeyState::Pressed,modifiers,..}
        |Command::SurfaceKey{key:Key::Function(9),state:KeyState::Pressed,modifiers,..}
        if modifiers & 12 == 12)
}

/// Explicit disposable-disk workload, independent of focused application.
pub fn requests_usb_diagnostic(command:Command)->bool {
    matches!(command,Command::Key{key:Key::Function(8),state:KeyState::Pressed,modifiers}
        |Command::ViewKey{key:Key::Function(8),state:KeyState::Pressed,modifiers,..}
        |Command::SurfaceKey{key:Key::Function(8),state:KeyState::Pressed,modifiers,..}
        if modifiers & 12 == 12)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    SurfacePointer {view:u64,configure:u64,kind:u32,x:i32,y:i32,button:u32,buttons:u32,modifiers:u32,dx:i32,dy:i32},
    SurfaceFocus {view:u64,active:bool},
    SurfaceKey {view:u64,key:Key,state:KeyState,modifiers:u32},
    ViewResize {window:WindowId,generation:u64,width:u32,height:u32},
    ViewFocus {window:Option<WindowId>,active:bool},
    ViewPointer { window:Option<WindowId>,configure:u64,kind:u32,x:i32,y:i32,button:u32,buttons:u32,modifiers:u32,dx:i32,dy:i32 },
    ViewKey { window:Option<WindowId>,key:Key,state:KeyState,modifiers:u32 },
    Focus(bool),
    Resize { width:u32, height:u32 },
    Pointer { kind:u32, x:i32, y:i32, button:u32, buttons:u32, modifiers:u32 },
    Key { key:Key, state:KeyState, modifiers:u32 },
    Wheel { precise:bool, x:i32, y:i32, dx:i32, dy:i32, buttons:u32, modifiers:u32 },
}
pub fn pointer_matches_configure(command:Command,applied:u64)->bool {
    match command {
        Command::ViewPointer{configure,kind:0|2|4|5|6,..}|Command::SurfacePointer{configure,kind:0|2|4|5|6,..}=>configure==applied,
        _=>true,
    }
}
fn queue_view_pointer(out:&mut VecDeque<Command>,command:Command) {
    // The front may be in a foreign call which reenters physical polling.
    // Only replace a later, unadopted move, never a dispatched head or edge.
    if out.len()>1 {
        if let (Some(Command::SurfacePointer{view:old,kind:2,buttons:old_buttons,modifiers:old_modifiers,..}),
            Command::SurfacePointer{view,kind:2,buttons,modifiers,..})=(out.back(),command) {
            if (*old,*old_buttons,*old_modifiers)==(view,buttons,modifiers) {*out.back_mut().unwrap()=command;return;}
        }
        if let (Some(Command::ViewPointer{window:old,kind:2,buttons:old_buttons,modifiers:old_modifiers,..}),
            Command::ViewPointer{window,kind:2,buttons,modifiers,..})=(out.back(),command) {
            if (*old,*old_buttons,*old_modifiers)==(window,buttons,modifiers) {
                *out.back_mut().unwrap()=command;return;
            }
        }
    }
    out.push_back(command);
}
#[derive(Clone, Copy)]
enum NavigationKey {
    Workspace(u8),
    Direction(aluminos_input::Axis, bool),
    GroupTab,
    ShowDesktop,
    ClipboardHistory,
    Launcher,
}

impl NavigationKey {
    fn from_key(key: Key) -> Option<Self> {
        use aluminos_input::Axis::{X, Y};
        Some(match key {
            Key::Us('0') => Self::Workspace(10),
            Key::Us(digit @ '1'..='9') => Self::Workspace(digit as u8 - b'0'),
            Key::Tab => Self::GroupTab,
            Key::Us('k') => Self::Launcher,
            Key::Us('d') => Self::ShowDesktop,
            Key::Us('v') => Self::ClipboardHistory,
            Key::Left => Self::Direction(X, false),
            Key::Right => Self::Direction(X, true),
            Key::Up => Self::Direction(Y, false),
            Key::Down => Self::Direction(Y, true),
            _ => return None,
        })
    }

    fn bit(self) -> u32 {
        let index = match self {
            Self::Workspace(index) => index - 1,
            Self::GroupTab => 14,
            Self::ClipboardHistory => 15,
            Self::Launcher => 16,
            Self::ShowDesktop => 17,
            Self::Direction(aluminos_input::Axis::X, forward) => 10 + u8::from(forward),
            Self::Direction(aluminos_input::Axis::Y, forward) => 12 + u8::from(forward),
        };
        1 << index
    }

    fn apply(self, desktop: &mut Desktop, registry: &mut Registry, moving: bool) -> Result<bool, ()> {
        match self {
            Self::ShowDesktop => {
                let area = aluminos_desktop::shell::active_output(desktop);
                let output = desktop.output_layout().for_rect(area);
                desktop.toggle_show_desktop(output).map_err(|_| ())?;
            }
            Self::Launcher => { desktop.request_launcher(); return Ok(false); }
            Self::ClipboardHistory => { desktop.request_clipboard_history(); return Ok(false); }
            Self::Workspace(target) => {
                let area = aluminos_desktop::shell::active_output(desktop);
                let output = desktop.output_layout().for_rect(area);
                if desktop.active_workspace(output) == target || (moving && desktop.focused().is_none()) {
                    return Ok(false);
                }
                if moving {
                    desktop.move_focused_to_workspace(output, target)
                } else {
                    desktop.switch_workspace(output, target)
                }.map_err(|_| ())?;
            }
            Self::GroupTab => {
                let Some(focused) = desktop.focused() else { return Ok(false) };
                let group = desktop.window_group(focused).ok_or(())?;
                let count = group.tabs().len();
                if count < 2 { return Ok(false); }
                let index = group.tabs().iter().position(|&id| id == focused).ok_or(())?;
                let next = if moving { (index + count - 1) % count } else { (index + 1) % count };
                desktop.select_group_tab(group.tabs()[next]).map_err(|_| ())?;
            }
            Self::Direction(axis, forward) => {
                let Some(next) = registry.directional_window(desktop, axis, forward) else { return Ok(false) };
                registry.focus(desktop, next).map_err(|_| ())?;
            }
        }
        Ok(true)
    }
}

#[derive(Default)]
pub struct Seat {
    surface_focus:Option<u64>,
    popup_restore:Option<(Option<u64>,Option<WindowId>)>,
    popup_button:Option<Button>,
    popup_dismiss_key:Option<Key>,
    menu_navigation_owners: [Option<u64>; 2],
    surface_capture:Option<u64>,
    surface_inside:Option<u64>,
    held:u16, caps:bool, num:bool, scroll:bool, buttons:u32, inside:bool, focused:bool, system_primary:bool,
    modifier_views:[Option<Option<WindowId>>;8],
    modifier_surfaces:[Option<u64>;8],
    switching:WindowSwitch,
    navigation_keys: u32,
    output_suspended:bool, shell_mode:bool, view_focus_known:bool, view_focus:Option<WindowId>, view_capture:Option<Option<WindowId>>, view_inside:Option<Option<WindowId>>,
}
impl Seat {
    pub fn new()->Self {Self {focused:true,..Self::default()}}
    pub fn lock_leds(&self)->u8 {u8::from(self.num)|(u8::from(self.caps)<<1)|(u8::from(self.scroll)<<2)}
    /// Supersede stale geometry and pointer coordinates, preserving adopted
    /// key/focus commands. Resizes are the complete current producer set, not
    /// merely windows changed by the most recent output event.
    pub fn replace_output_commands(&mut self,out:&mut VecDeque<Command>,resizes:impl IntoIterator<Item=Command>) {
        let resuming=core::mem::replace(&mut self.output_suspended,false);
        out.retain(|command| (resuming && matches!(command,Command::SurfacePointer{kind:1,..}|Command::ViewPointer{kind:1,..}|Command::Pointer{kind:1,..}))
            || !matches!(command,Command::Resize{..}|Command::ViewResize{..}
                |Command::SurfacePointer{..}|Command::ViewPointer{..}|Command::Pointer{..}|Command::Wheel{..}));
        self.output_changed(out);
        out.extend(resizes);
    }
    /// Unsupported output: queued commands have not been adopted by the
    /// frontend and carry obsolete geometry. Already-adopted HTML transactions
    /// are independent and finish normally. Release delivered pointer/modifier
    /// state once; physical reports are drained by the owner while suspended.
    pub fn suspend_output(&mut self,out:&mut VecDeque<Command>) {
        if core::mem::replace(&mut self.output_suspended,true) {return;}
        // A physical release may already have cleared held/buttons while its
        // DOM command is still Busy. Focus commands likewise couple the seat's
        // already-updated target to the frontend. Neither may be discarded.
        out.retain(|command|matches!(command,Command::SurfaceFocus{..}|Command::SurfaceKey{state:KeyState::Released,..}|Command::ViewFocus{..}|Command::Focus(_)
            |Command::ViewKey{state:KeyState::Released,..}|Command::Key{state:KeyState::Released,..}
            |Command::SurfacePointer{kind:1,..}|Command::ViewPointer{kind:1,..}|Command::Pointer{kind:1,..}));
        self.output_changed(out);
        self.switching.reset();
        self.navigation_keys = 0;
        for (index,(bit,key)) in [(1,Key::LeftShift),(2,Key::RightShift),(4,Key::LeftControl),(8,Key::RightControl),
            (16,Key::LeftAlt),(32,Key::RightAlt),(64,Key::LeftMeta),(128,Key::RightMeta)].into_iter().enumerate() {
            if self.held&bit==0 {continue;}
            let window=self.modifier_views[index].unwrap_or(self.view_focus);
            let surface=self.modifier_surfaces[index];
            self.key(key,KeyState::Released);
            let modifiers=self.modifiers();
            out.push_back(if let Some(view)=surface {Command::SurfaceKey{view,key,state:KeyState::Released,modifiers}} else if self.shell_mode {Command::ViewKey{window,key,state:KeyState::Released,modifiers}}
                else {Command::Key{key,state:KeyState::Released,modifiers}});
        }
    }
    /// End delivered DOM button state before a mode change invalidates absolute
    /// coordinates. Keys/modifiers survive; pointer reports must become known anew.
    pub fn output_changed(&mut self,out:&mut VecDeque<Command>) {
        if self.switching.capturing() || self.switching.active() {self.switching.reset();}
        self.release_pointer(out);
    }
    fn release_pointer(&mut self,out:&mut VecDeque<Command>) {
        if self.shell_mode {
            if let Some(view)=self.surface_capture.take() {
                for button in [1,2,4,8,16] {if self.buttons&button!=0 {
                    self.buttons&=!button;
                    out.push_back(Command::SurfacePointer{view,configure:0,kind:1,x:0,y:0,button,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers()),dx:0,dy:0});
                }}
            }
            if let Some(view)=self.surface_inside.take() {
                out.push_back(Command::SurfacePointer{view,configure:0,kind:3,x:0,y:0,button:0,buttons:0,modifiers:browser_modifiers(self.modifiers()),dx:0,dy:0});
            }
            let target=self.view_capture.or(self.view_inside).unwrap_or(None);
            for button in [1,2,4,8,16] {if self.buttons&button!=0 {self.buttons&=!button;out.push_back(Command::ViewPointer{window:target,configure:0,kind:1,x:0,y:0,button,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers()),dx:0,dy:0});}}
            if let Some(window)=self.view_inside {out.push_back(Command::ViewPointer{window,configure:0,kind:3,x:0,y:0,button:0,buttons:0,modifiers:browser_modifiers(self.modifiers()),dx:0,dy:0});}
            self.view_inside=None;self.view_capture=None;self.system_primary=false;return;
        }

        for button in [1,2,4,8,16] {
            if self.buttons&button!=0 {
                self.buttons&=!button;
                out.push_back(Command::Pointer{kind:1,x:0,y:0,button,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers())});
            }
        }
        if self.inside {out.push_back(Command::Pointer{kind:3,x:0,y:0,button:0,buttons:0,modifiers:browser_modifiers(self.modifiers())});}
        self.inside=false;self.system_primary=false;
    }
    pub fn enable_shell(&mut self) {self.shell_mode=true;}
    pub fn focus_view(&mut self,window:Option<WindowId>,primary:WindowId,out:&mut VecDeque<Command>) {
        if let Some(view)=self.surface_focus.take() {out.push_back(Command::SurfaceFocus{view,active:false});self.view_focus_known=false;}
        if self.view_focus_known && self.view_focus==window {return;}
        self.switching.external_focus();
        self.switch_focus(window,primary,out);
    }
    fn switch_focus(&mut self,window:Option<WindowId>,primary:WindowId,out:&mut VecDeque<Command>) {
        if let Some(view)=self.surface_focus.take() {out.push_back(Command::SurfaceFocus{view,active:false});self.view_focus_known=false;}
        if self.view_focus_known && self.view_focus==window {return;}
        if self.view_focus_known {out.push_back(Command::ViewFocus{window:self.view_focus,active:false});}
        out.push_back(Command::ViewFocus{window,active:true});
        self.view_focus_known=true;self.view_focus=window;self.focused=window==Some(primary);
    }
    pub fn retain_surfaces(&mut self,live:&[u64],out:&mut VecDeque<Command>) {
        if self.surface_capture.is_some_and(|v|!live.contains(&v)) {self.release_pointer(out);}
        if self.surface_inside.is_some_and(|v|!live.contains(&v)) {self.surface_inside=None;}
        if let Some(view)=self.surface_focus.filter(|v|!live.contains(v)) {
            self.surface_focus=None;self.view_focus_known=false;
            out.push_back(Command::SurfaceFocus{view,active:false});
        }
    }
    fn reconcile_popup(&mut self,desktop:&Desktop,primary:WindowId,out:&mut VecDeque<Command>) {
        if let Some(view)=desktop.active_popup() {
            if self.popup_restore.is_none() {self.popup_restore=Some((self.surface_focus,self.view_focus));}
            self.focus_surface(view,out);
        } else if let Some((surface,window))=self.popup_restore.take() {
            if let Some(view)=surface.filter(|v|desktop.decoration_origin(*v).is_some()) {self.focus_surface(view,out);}
            else {self.switch_focus(window.filter(|w|desktop.input_bounds(*w).is_some()).or(desktop.focused()),primary,out);}
        }
    }
    pub fn active_surface(&self)->Option<u64> {self.surface_focus}
    pub fn active_view(&self)->Option<Option<WindowId>> {self.shell_mode.then_some(self.view_focus)}
    fn focus_surface(&mut self,view:u64,out:&mut VecDeque<Command>) {
        if self.surface_focus==Some(view) {return;}
        if let Some(old)=self.surface_focus {out.push_back(Command::SurfaceFocus{view:old,active:false});}
        else if self.view_focus_known {out.push_back(Command::ViewFocus{window:self.view_focus,active:false});}
        out.push_back(Command::SurfaceFocus{view,active:true});self.surface_focus=Some(view);
    }
    /// Metadata/close transitions repair a native view's focus, but must not
    /// steal an intentional shell address/editor focus. New window activation
    /// uses the explicit focus_view path after producer creation succeeds.
    pub fn composition_focus(&mut self,window:Option<WindowId>,primary:WindowId,out:&mut VecDeque<Command>) {
        if self.surface_focus.is_none() && (!self.view_focus_known || self.view_focus.is_some()) {self.focus_view(window,primary,out);}
    }
    fn view_pointer(&mut self,desktop:&Desktop,primary:WindowId,button:Option<(Button,bool)>,wheel:Option<(i32,i32,bool)>,out:&mut VecDeque<Command>) {
        let Some(p)=desktop.pointer() else{return;};
        if desktop.pointer_capture().is_some() {return;}
        let popup=desktop.popup_hit(p);
        let decoration=desktop.decoration_hit(p).filter(|(_,_,action,_)|*action!=101 && ((*action != 100 && *action < 105) || button.is_none_or(|(b,_)|b!=Button::Primary)));
        if let Some(view)=self.surface_capture.or(popup).or(decoration.filter(|_|self.view_capture.is_none()).map(|(_,view,_,_)|view)) {
            if let Some(window)=self.view_inside.take() {out.push_back(Command::ViewPointer{window,configure:0,kind:3,x:0,y:0,button:0,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers()),dx:0,dy:0});}
            if let Some(old)=self.surface_inside.replace(view).filter(|old|*old!=view) {out.push_back(Command::SurfacePointer{view:old,configure:0,kind:3,x:0,y:0,button:0,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers()),dx:0,dy:0});}
            let Some(origin)=desktop.popup_bounds(view).map(|r|aluminos_scene::Point{x:r.x,y:r.y}).or_else(||desktop.decoration_origin(view)) else{self.surface_capture=None;return;};
            let (x,y)=(p.x-origin.x,p.y-origin.y);
            let configure=desktop.popup_configure(view).or_else(||desktop.decoration_configure(view)).unwrap_or(0);
            let modifiers=browser_modifiers(self.modifiers());
            let (dx,dy,precise)=wheel.unwrap_or((0,0,false));
            if let Some((button,down))=button {
                let bit=match button {Button::Primary=>1,Button::Secondary=>2,Button::Middle=>4,Button::Back=>8,Button::Forward=>16,_=>return};
                if down {
                    if self.buttons==0 {self.surface_capture=Some(view);}
                    self.buttons|=bit;
                    if button==Button::Primary {self.focus_surface(view,out);}
                } else {if self.buttons&bit==0 {return;}self.buttons&=!bit;}
                out.push_back(Command::SurfacePointer{view,configure,kind:if down{0}else{1},x,y,button:bit,buttons:self.buttons,modifiers,dx:0,dy:0});
                if self.buttons==0 {self.surface_capture=None;}
            } else {
                queue_view_pointer(out,Command::SurfacePointer{view,configure,kind:if precise{6}else if wheel.is_some(){4}else{2},x,y,button:0,buttons:self.buttons,modifiers,dx,dy});
            }
            return;
        }
        if let Some(view)=self.surface_inside.take() {out.push_back(Command::SurfacePointer{view,configure:0,kind:3,x:0,y:0,button:0,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers()),dx:0,dy:0});}
        if desktop.active_popup().is_some() {return;}
        if self.view_capture.is_none() && !desktop.shell_interactive_hit(p)
            && desktop.window_at(p).is_some_and(|w| desktop.waiting_for_group_frame(w)) { return; }
        let hit=if desktop.shell_interactive_hit(p) || desktop.pointer_capture().is_some() {None} else {
            desktop.window_at(p)
                .filter(|&id|desktop.content_bounds(id).is_some_and(|b|p.y>=b.y))
        };
        if let Some(Some(captured)) = self.view_capture
            && desktop.input_bounds(captured).is_none()
        {
            self.release_pointer(out);
        }
        let target=self.view_capture.unwrap_or(hit);
        let coordinate=|target:Option<WindowId>|target.and_then(|id|desktop.content_bounds(id)).map_or((p.x,p.y),|b|(p.x-b.x,p.y-b.y));
        let (x,y)=coordinate(target);
        let configure=target.and_then(|id|desktop.input_configure(id)).unwrap_or(0);
        let modifiers=browser_modifiers(self.modifiers());
        if let Some((button,down))=button {
            // Desktop may decline a raise under metadata exhaustion. A hit is
            // not focus admission; do not deliver a down (or capture) for it.
            if down && button==Button::Primary && target.is_some() && desktop.focused()!=target {return;}
            let bit=match button {Button::Primary=>1,Button::Secondary=>2,Button::Middle=>4,Button::Back=>8,Button::Forward=>16,_=>return};
            if down {
                if self.buttons==0 {self.view_capture=Some(target);}
                self.buttons|=bit;
                if button==Button::Primary {self.focus_view(target,primary,out);}
            }else{if self.buttons&bit==0{return;}self.buttons&=!bit;}
            out.push_back(Command::ViewPointer{window:target,configure,kind:if down{0}else{1},x,y,button:bit,buttons:self.buttons,modifiers,dx:0,dy:0});
            if self.buttons==0 {self.view_capture=None;}
        }else{
            if self.view_inside.is_some_and(|old|old!=target) {
                let old=self.view_inside.unwrap();let (x,y)=coordinate(old);
                out.push_back(Command::ViewPointer{window:old,configure:old.and_then(|id|desktop.input_configure(id)).unwrap_or(0),kind:3,x,y,button:0,buttons:self.buttons,modifiers,dx:0,dy:0});
            }
            let (dx,dy,precise)=wheel.unwrap_or((0,0,false));
            queue_view_pointer(out,Command::ViewPointer{window:target,configure,kind:if precise{6}else if wheel.is_some(){4}else{2},x,y,button:0,buttons:self.buttons,modifiers,dx,dy});
        }
        self.view_inside=Some(target);
    }
    fn modifiers(&self)->u32 {
        u32::from(self.held&3!=0) | (u32::from(self.caps)<<1)
            | (u32::from(self.held&12!=0)<<2) | (u32::from(self.held&48!=0)<<3)
            | (u32::from(self.held&192!=0)<<4)
    }
    fn key(&mut self,key:Key,state:KeyState) {
        let bit:u16=match key {Key::LeftShift=>1,Key::RightShift=>2,Key::LeftControl=>4,
            Key::RightControl=>8,Key::LeftAlt=>16,Key::RightAlt=>32,
            Key::LeftMeta=>64,Key::RightMeta=>128,_=>0};
        if bit!=0 {
            let index=bit.trailing_zeros() as usize;
            if state==KeyState::Released {self.held&=!bit;self.modifier_views[index]=None;self.modifier_surfaces[index]=None;}
            else {
                if self.held&bit==0 {self.modifier_views[index]=Some(self.view_focus);self.modifier_surfaces[index]=self.surface_focus;}
                self.held|=bit;
            }
        }
        if key==Key::CapsLock && state==KeyState::Pressed {self.caps=!self.caps;}
        if key==Key::NumLock && state==KeyState::Pressed {self.num=!self.num;}
        if key==Key::ScrollLock && state==KeyState::Pressed {self.scroll=!self.scroll;}
    }
    fn pointer(&mut self,desktop:&Desktop,window:WindowId,button:Option<(Button,bool)>,out:&mut VecDeque<Command>) {
        if self.shell_mode {self.view_pointer(desktop,window,button,None,out);return;}
        let Some(p)=desktop.pointer() else{return;};
        let Some(w)=desktop.content_bounds(window) else{return;};
        let (x,y)=(p.x-w.x,p.y-w.y);
        if self.system_primary && (button.is_none() || matches!(button,Some((Button::Primary,_)))) {
            if self.inside {out.push_back(Command::Pointer{kind:3,x,y,button:0,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers())});}
            self.inside=false;
            return;
        }
        let inside=!self.system_primary && !desktop.shell_interactive_hit(p) && x>=0 && y>=0 && (x as u32)<w.width && (y as u32)<w.height;
        if let Some((button,down))=button {
            if down && button==Button::Primary && desktop.focused()!=Some(window) {return;}
            let bit=match button {Button::Primary=>1,Button::Secondary=>2,Button::Middle=>4,Button::Back=>8,Button::Forward=>16,Button::Contact=>return};
            if down && inside {self.buttons|=bit;}
            else if down || self.buttons&bit==0 {return;}
            else {self.buttons&=!bit;}
            out.push_back(Command::Pointer{kind:if down{0}else{1},x,y,button:bit,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers())});
        }else if inside || self.buttons!=0 {
            out.push_back(Command::Pointer{kind:2,x,y,button:0,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers())});
        }else if self.inside {
            out.push_back(Command::Pointer{kind:3,x,y,button:0,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers())});
        }
        self.inside=inside;
    }
    fn apply(&mut self,desktop:&mut Desktop,window:WindowId,events:&[Event],out:&mut VecDeque<Command>) {
        let before=desktop.content_bounds(window);
        desktop.batch(events);
        if let (Some(before),Some(after))=(before,desktop.content_bounds(window)) {
            if !self.shell_mode && (before.width,before.height)!=(after.width,after.height) {
                out.push_back(Command::Resize{width:after.width,height:after.height});
            }
        }
    }
    fn switch_modifiers(&mut self,mask:u16,state:KeyState,out:&mut VecDeque<Command>) {
        for (index,key) in [Key::LeftShift,Key::RightShift,Key::LeftControl,Key::RightControl,
            Key::LeftAlt,Key::RightAlt,Key::LeftMeta,Key::RightMeta].into_iter().enumerate() {
            let bit=1<<index;
            if mask&bit==0 {continue;}
            if (state==KeyState::Released) != (self.held&bit!=0) {continue;}
            let window=if state==KeyState::Released {self.modifier_views[index].unwrap_or(self.view_focus)} else {self.view_focus};
            let surface=if state==KeyState::Released {self.modifier_surfaces[index]}else{self.surface_focus};
            self.key(key,state);
            out.push_back(if let Some(view)=surface {Command::SurfaceKey{view,key,state,modifiers:self.modifiers()}}else{Command::ViewKey{window,key,state,modifiers:self.modifiers()}});
        }
    }
    fn switch_outcome(&mut self,desktop:&mut Desktop,primary:WindowId,result:Outcome,out:&mut VecDeque<Command>)->Result<bool,()> {
        // Snapshot admission has already succeeded. Balance the old target's
        // actual delivered modifiers BEFORE the focus pair reaches a frontend.
        if result.capture_started {self.switch_modifiers(PARTICIPANTS,KeyState::Released,out);}
        if result.capture_started || result.focus.is_some_and(|window|self.view_focus!=Some(window)) {
            self.release_pointer(out);desktop.reset_pointer().map_err(|_|())?;
        }
        if let Some(window)=result.focus {self.switch_focus(Some(window),primary,out);}
        self.switch_modifiers(result.restore_modifiers,KeyState::Pressed,out);
        // A refused snapshot leaves focus/capture untouched and consumes only
        // its Tab pair. No input-service failure is manufactured for NoSpace.
        Ok(result.changed)
    }
    /// Shell-only native switch policy. Ordinary ranges retain the existing
    /// batch route (including absolute-axis grouping); no JS or extra registry.
    /// Returns composition damage even when final focus equals initial focus.
    pub fn batch_registered(&mut self,desktop:&mut Desktop,registry:&mut Registry,primary:WindowId,
        events:&[Event],out:&mut VecDeque<Command>)->Result<bool,()> {
        if !self.shell_mode {self.batch(desktop,primary,events,out)?;return Ok(false);}
        if self.output_suspended {return Ok(false);}
        // Covers all ordinary commands plus eight modifier balances, pointer
        // releases, focus pairs and re-presses per event, before any mutation.
        out.try_reserve(events.len().checked_mul(40).and_then(|n|n.checked_add(24)).ok_or(())?).map_err(|_|())?;
        let result=self.switching.reconcile(registry,desktop);
        let mut changed=self.switch_outcome(desktop,primary,result,out)?;
        let mut start=0;
        for (index,event) in events.iter().copied().enumerate() {
            if !matches!(event,Event::Key{..}|Event::Resynchronize) && !self.switching.capturing() && !self.switching.active() {continue;}
            if start<index {self.batch(desktop,primary,&events[start..index],out)?;}
            if let Event::Key { key, state } = event
                && let Some(shortcut) = NavigationKey::from_key(key)
            {
                let bit = shortcut.bit();
                if self.navigation_keys & bit != 0 {
                    if state == KeyState::Released { self.navigation_keys &= !bit; }
                    start = index + 1;
                    continue;
                }
                let shift = self.held & 3 != 0;
                let allowed = match shortcut {
                    NavigationKey::GroupTab => self.held & 48 != 0 && self.held & 12 == 0,
                    NavigationKey::ShowDesktop | NavigationKey::Launcher | NavigationKey::ClipboardHistory | NavigationKey::Direction(..) => !shift && self.held & 60 == 0,
                    NavigationKey::Workspace(_) => self.held & 60 == 0,
                };
                let desktop_search = matches!(shortcut, NavigationKey::Launcher) && desktop.focused().is_none()
                    && desktop.active_popup().is_none() && self.surface_focus.is_none()
                    && self.held & 12 != 0 && self.held & !12 == 0;
                if state == KeyState::Pressed && ((self.held & 192 != 0 && allowed) || desktop_search)
                {
                    if shortcut.apply(desktop, registry, shift)? {
                        let modifiers = self.held;
                        self.release_pointer(out);
                        self.switch_modifiers(modifiers, KeyState::Released, out);
                        self.focus_view(desktop.focused(), primary, out);
                        self.switch_modifiers(modifiers, KeyState::Pressed, out);
                        changed = true;
                    }
                    self.navigation_keys |= bit;
                    start = index + 1;
                    continue;
                }
            }
            let result=self.switching.event(registry,desktop,event);
            changed|=self.switch_outcome(desktop,primary,result,out)?;
            if matches!(event,Event::Resynchronize) {
                self.navigation_keys = 0;
                self.switch_modifiers(u16::MAX,KeyState::Released,out);
                self.release_pointer(out);desktop.batch(core::slice::from_ref(&event));
                let result=self.switching.reconcile(registry,desktop);
                self.switch_outcome(desktop,primary,result,out)?;
                changed=true;start=index+1;
            } else {start=if result.consumed {index+1} else {index};}
        }
        if start<events.len() {self.batch(desktop,primary,&events[start..],out)?;}
        Ok(changed)
    }
    pub fn batch(&mut self,desktop:&mut Desktop,window:WindowId,events:&[Event],out:&mut VecDeque<Command>)->Result<(),()> {
        if self.output_suspended {return Ok(());}
        if events.iter().any(|e|matches!(e,Event::Resynchronize)){return Err(());}
        // Each input event can add a resize, a focus pair, a leave and a
        // pointer/key command. Reserve metadata before changing held state;
        // exhaustion is an allocation failure, not a fixed pending-input quota.
        out.try_reserve(events.len().checked_mul(8).and_then(|n|n.checked_add(4)).ok_or(())?).map_err(|_|())?;
        self.reconcile_popup(desktop,window,out);
        let mut start=0;
        for (i,event) in events.iter().enumerate() {
            if matches!(event,Event::Absolute{..}|Event::Relative{..}) {continue;}
            if start<i {self.apply(desktop,window,&events[start..i],out);self.pointer(desktop,window,None,out);}
            // Dismissal consumes the complete physical pair, so the click
            // cannot activate the window which was hidden behind the menu.
            let consumed=match *event {
                Event::Button{button,pressed} if self.popup_button==Some(button)=>{if !pressed {self.popup_button=None;}true},
                Event::Button{button,pressed:true} if desktop.menu_views().next().is_some()
                    && desktop.pointer().is_none_or(|p|desktop.popup_hit(p).is_none())=>{
                    desktop.dismiss_popups().map_err(|_|())?;self.release_pointer(out);self.popup_button=Some(button);true
                },
                Event::Key{key,state} if self.popup_dismiss_key==Some(key)=>{if state==KeyState::Released {self.popup_dismiss_key=None;}true},
                Event::Key { key: Key::Escape, state: KeyState::Pressed } if self.shell_mode && desktop.cancel_gesture().map_err(|_| ())? => {
                    self.focus_view(desktop.focused(), window, out);
                    self.popup_dismiss_key = Some(Key::Escape);
                    true
                }
                Event::Key { key: key @ (Key::Escape | Key::Tab), state } if self.shell_mode => {
                    let index = usize::from(key == Key::Tab);
                    if state == KeyState::Pressed {
                        self.menu_navigation_owners[index] = desktop.active_popup();
                    }
                    // EffectWeb owns back navigation, focus cycling and dismissal.
                    // Keep the release with the menu even when keydown closes it.
                    let owner = self.menu_navigation_owners[index];
                    if state == KeyState::Released { self.menu_navigation_owners[index] = None; }
                    if let Some(view) = owner {
                        if desktop.popup_bounds(view).is_some() {
                            out.push_back(Command::SurfaceKey { view, key, state, modifiers: self.modifiers() });
                        }
                    }
                    owner.is_some()
                },
                _=>false,
            };
            if consumed {self.reconcile_popup(desktop,window,out);start=i+1;continue;}
            if self.shell_mode && matches!(event, Event::Button { button: Button::Primary, pressed: false }) {
                desktop.snap_drag_at_release().map_err(|_| ())?;
            }
            desktop.batch(core::slice::from_ref(event));
            match *event {
                Event::Button{button,pressed}=>{
                    if button == Button::Primary && pressed {
                        self.system_primary = if self.shell_mode { desktop.pointer_capture().is_some() }
                            else { desktop.pointer_capture() == Some(window) };
                    }
                    let focused=desktop.focused()==Some(window);
                    if !self.shell_mode && focused!=self.focused {out.push_back(Command::Focus(focused));self.focused=focused;}
                    if self.shell_mode && self.system_primary && button == Button::Primary {
                        self.focus_view(desktop.focused(), window, out);
                    } else {
                        self.pointer(desktop,window,Some((button,pressed)),out);
                    }
                    if button==Button::Primary && !pressed {self.system_primary=false;}
                }
                Event::Scroll{axis,steps} | Event::ScrollPrecise{axis,units:steps}=>{
                    let precise = matches!(event, Event::ScrollPrecise { .. });
                    let delta = if precise { steps } else { steps.saturating_mul(120) };
                    if self.shell_mode {
                        let wheel=match axis {aluminos_input::Axis::X=>(delta,0,precise),aluminos_input::Axis::Y=>(0,delta,precise)};
                        self.view_pointer(desktop,window,None,Some(wheel),out);
                    }else if !self.system_primary {
                        if let (Some(p),Some(w))=(desktop.pointer(),desktop.content_bounds(window)) {
                            let (x,y)=(p.x-w.x,p.y-w.y);
                            if x>=0 && y>=0 && (x as u32)<w.width && (y as u32)<w.height {
                                let (dx,dy)=match axis {aluminos_input::Axis::X=>(delta,0),aluminos_input::Axis::Y=>(0,delta)};
                                out.push_back(Command::Wheel{precise,x,y,dx,dy,buttons:self.buttons,modifiers:browser_modifiers(self.modifiers())});
                            }
                        }
                    }
                }
                Event::Key{key,state}=>{self.key(key,state);if self.shell_mode {
                    if key==Key::Us('l') && state==KeyState::Pressed && self.modifiers()&(4|8|16)==4 {
                        if let Some(target)=desktop.focused() {self.focus_view(Some(target),window,out);}
                    }
                    if let Some(view)=self.surface_focus {out.push_back(Command::SurfaceKey{view,key,state,modifiers:self.modifiers()});}
                    else {out.push_back(Command::ViewKey{window:self.view_focus,key,state,modifiers:self.modifiers()});}
                }else if self.focused {
                    out.push_back(Command::Key{key,state,modifiers:self.modifiers()});
                }}
                _=>{}
            }
            start=i+1;
        }
        if start<events.len(){self.apply(desktop,window,&events[start..],out);self.pointer(desktop,window,None,out);}
        Ok(())
    }
}
pub fn browser_modifiers(system:u32)->u32 {
    ((system>>3)&1) | ((system>>1)&2) | ((system&1)<<2) | ((system>>1)&8)
}
pub fn system_key(key:Key)->(u32,u32) {
    match key {Key::Us(c)=>(1,c as u32),Key::Backspace=>(3,0),Key::Escape=>(4,0),Key::Enter=>(5,0),Key::Tab=>(6,0),_=>(7,0)}
}
/// UI-only views use upstream KeyEvents directly, with the same modifier ABI as
/// browser pointer/legacy key delivery. Text derives from the native US seat.
pub fn view_key_event(key:Key,state:KeyState,system:u32)->(u32,u32,u32,u32,u32) {
 let scalar=if system&(4|8|16)!=0 {0} else if let Key::Us(c)=key {
  let shift=system&1!=0;
  if c.is_ascii_alphabetic(){if shift^(system&2!=0){c.to_ascii_uppercase()as u32}else{c as u32}}
  else if !shift {c as u32} else {
   let plain = r#"`1234567890-=[]\;',./"#;let shifted = r#"~!@#$%^&*()_+{}|:"<>?"#;
   plain.chars().position(|p|p==c).and_then(|i|shifted.chars().nth(i)).unwrap_or(c) as u32
  }
 }else{0};
 (u32::from(state!=KeyState::Released),browser_key(key),browser_modifiers(system),scalar,u32::from(state==KeyState::Repeat))
}
/// Native browser views require a nonempty viewport below the shell title.
#[allow(dead_code, reason = "Default 100%-scale shorthand exercised by host tests")]
pub fn view_content_size(width:u32,outer_height:u32)->Option<(u32,u32)> {
 view_content_size_with_title(width, outer_height, aluminos_desktop::shell::TITLE_HEIGHT)
}
pub fn view_content_size_with_title(width:u32,outer_height:u32,title_height:u32)->Option<(u32,u32)> {
 let height=outer_height.checked_sub(title_height)?;
 if width==0 || height==0 || width>i32::MAX as u32 || outer_height>i32::MAX as u32 {return None;}
 Some((width,height))
}
/// The system font API takes a positive u16 size; no desktop policy clamp.
pub fn preedit_font_size(height:i32)->Option<u16> {u16::try_from(height).ok().filter(|size|*size!=0)}
/// Pinned LibWeb/UIEvents/KeyCode.h values. Text insertion always uses Interaction.
pub fn browser_key(key:Key)->u32 {
    match key {
        Key::Us(c @ 'a'..='z')=>c.to_ascii_uppercase() as u32,
        Key::Us(c @ '0'..='9')=>c as u32,Key::Us(' ')=>0x20,
        Key::Us('\'')=>0x7d,Key::Backspace=>8,Key::Tab=>9,Key::Enter=>13,
        Key::LeftShift=>0x10,Key::RightShift=>0xb0,Key::LeftControl=>0x11,Key::RightControl=>0xb1,
        Key::LeftAlt=>0x12,Key::RightAlt=>0xb2,Key::CapsLock=>0x14,Key::Escape=>0x1b,
        Key::NumLock=>0x90,Key::ScrollLock=>0x91,
        Key::PageUp=>0x21,Key::PageDown=>0x22,Key::End=>0x23,Key::Home=>0x24,
        Key::Left=>0x25,Key::Up=>0x26,Key::Right=>0x27,Key::Down=>0x28,Key::Delete=>0x2e,
        Key::Insert=>0x7e,Key::Function(n @ 1..=12)=>0x6f+u32::from(n),_=>0,
    }
}
/// Completed user rejection is not a successful DOM mutation, nor permission
/// to retry/fall back. BUSY occurs before the frontend performs the operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch { Completed, Rejected(u32), Busy }
/// One queued/running owner delivery. Nested polling cannot schedule another
/// frontend call until the runtime retires the first capture, including cancel.
#[derive(Default)]
pub struct Delivery { outstanding:bool, retry:bool }
impl Delivery {
    pub fn reserve(&mut self,has_work:bool)->bool {
        if !has_work {self.retry=false;return false;}
        if self.outstanding {return false;}
        self.outstanding=true;true
    }
    /// Record only the result of the reserved owner callback. BUSY occurs
    /// before frontend mutation and must yield before trying the same command.
    pub fn observe(&mut self,result:Dispatch)->bool {
        if !self.outstanding {return false;}
        self.retry=matches!(result,Dispatch::Busy);true
    }
    pub fn retry_delay_ms(&self)->u64 {u64::from(self.retry)}
    pub fn retire(&mut self)->bool {core::mem::replace(&mut self.outstanding,false)}
}
pub fn disposition(status:u32)->Result<Dispatch,u32> {
    match status {
        0=>Ok(Dispatch::Completed),
        1|4|13=>Ok(Dispatch::Rejected(status)),
        12=>Ok(Dispatch::Busy),
        other=>Err(other),
    }
}
pub fn view_disposition(command:Command,status:u32)->Result<Dispatch,u32> {
    // The primary browser-entry ABI returns QUEUE_FULL (7) before admission;
    // the per-window shell ABI translates the same result to BUSY (12).
    if status == 7 && matches!(command, Command::Resize{..} | Command::Focus(_)
        | Command::Pointer{..} | Command::Wheel{..} | Command::Key{..}) {
        return Ok(Dispatch::Busy);
    }
    if matches!(command,Command::ViewResize{..}) && status==12 {return Ok(Dispatch::Busy);}
    if matches!(command,Command::ViewResize{..}|Command::Resize{..}) && status!=0 {return Err(status);}
    disposition(status)
}
/// Drain at most eight synchronous frontend calls. Each closure must end its
/// own borrow/mask before returning; BUSY and errors retain the current command.
/// The caller refreshes the authoritative frontend snapshot once after draining.
pub fn drain_commands(
    mut next: impl FnMut() -> Option<Command>,
    mut dispatch: impl FnMut(Command) -> Result<Dispatch,u32>,
    mut retire: impl FnMut(Dispatch),
) -> Result<(),u32> {
    for _ in 0..8 {
        let Some(command)=next() else {break;};
        match dispatch(command)? {
            Dispatch::Busy=>break,
            result=>retire(result),
        }
    }
    Ok(())
}
#[derive(Default)]
pub struct Batches(pub Vec<Vec<Event>>,bool,Option<u64>);
impl Batches {
    pub fn oldest_observation(&self) -> Option<u64> { self.2 }
    pub fn device_boundary(&mut self) {self.1=false;}
}
impl InputSink for Batches {
    fn batch_at(&mut self, events:&[Event], ns:u64) {
        if !events.is_empty() {
            self.2=Some(self.2.map_or(ns,|previous|previous.min(ns)));
        }
        self.batch(events);
    }
    fn batch(&mut self,events:&[Event]) {
        // Consecutive motion-only reports describe one pending seat update.
        // Keep axis order; Seat already applies the final coordinates before
        // dispatch. Never combine across transitions or physical devices.
        let motion=!events.is_empty() && events.iter().all(|e|matches!(e,Event::Absolute{..}|Event::Relative{..}));
        if motion && self.1 {self.0.last_mut().expect("pending motion").extend_from_slice(events);}
        else {self.0.push(events.to_vec());}
        self.1=motion;
    }
}

#[cfg(not(test))]
mod native {
    use super::*;
    use crate::browser_owner::BrowserOwner;
    use aluminos_browser_interaction::{KeyEvent,OwnedText,Session};
    use core::{ffi::c_void,ptr};
    #[repr(C)]
    pub struct Snapshot {
        pub focused:u32,pub editable:u32,pub caret_valid:u32,pub composing:u32,
        pub view_id:u64,pub editor_id:u64,pub session:Session,
        pub x:i32,pub y:i32,pub width:i32,pub height:i32,
        pub selection_start:u32,pub selection_end:u32,pub preedit:OwnedText,
    }
    const _: () = {
        assert!(core::mem::size_of::<Snapshot>()==104);
        assert!(core::mem::offset_of!(Snapshot,session)==32);
        assert!(core::mem::offset_of!(Snapshot,x)==48);
        assert!(core::mem::offset_of!(Snapshot,preedit)==72);
    };
    impl Snapshot {
        fn empty()->Self {Self {focused:0,editable:0,caret_valid:0,composing:0,view_id:0,editor_id:0,
            session:Session::default(),x:0,y:0,width:0,height:0,selection_start:0,selection_end:0,
            preedit:OwnedText {data:ptr::null(),size:0,owner:ptr::null_mut(),release:None}}}
    }
    unsafe extern "C" {
        fn aluminos_browser_entry_v1_resize(width:u32,height:u32)->u32;
        fn aluminos_browser_entry_v1_interaction_focus(active:u32)->u32;
        fn aluminos_browser_entry_v1_interaction_key(event:KeyEvent)->u32;
        fn aluminos_browser_entry_v1_key(down:u32,key:u32,modifiers:u32,scalar:u32,repeat:u32)->u32;
        fn aluminos_browser_entry_v1_pointer(kind:u32,x:i32,y:i32,button:u32,buttons:u32,modifiers:u32,dx:i32,dy:i32)->u32;
        fn aluminos_browser_entry_v1_interaction_snapshot(out:*mut Snapshot)->u32;
        fn aluminos_shell_v1_interaction_snapshot(view:u64,out:*mut Snapshot)->u32;
    }
    /// One command per outer pump. BUSY keeps the command for the next pump.
    pub fn dispatch(command:Command)->Result<Dispatch,u32> {
        // SAFETY: sole authenticated owner calls outside masks/borrows after
        // entry initialization. All arguments are bounded native scalars.
        let status=unsafe {match command {
            Command::SurfacePointer{..}|Command::SurfaceFocus{..}|Command::SurfaceKey{..}|Command::ViewPointer{..}|Command::ViewKey{..}|Command::ViewResize{..}|Command::ViewFocus{..}=>return Err(1),
            Command::Resize{width,height}=>aluminos_browser_entry_v1_resize(width,height),
            Command::Focus(active)=>aluminos_browser_entry_v1_interaction_focus(u32::from(active)),
            Command::Pointer{kind,x,y,button,buttons,modifiers}=>aluminos_browser_entry_v1_pointer(kind,x,y,button,buttons,modifiers,0,0),
            Command::Wheel{precise,x,y,dx,dy,buttons,modifiers}=>aluminos_browser_entry_v1_pointer(if precise{6}else{4},x,y,0,buttons,modifiers,dx,dy),
            Command::Key{key,state,modifiers}=>{
                let (kind,label)=system_key(key);
                let status=aluminos_browser_entry_v1_interaction_key(KeyEvent{key:kind,us_label:label,pressed:u32::from(state!=KeyState::Released),modifiers});
                if matches!(status,10|11|14) {
                    let (down,key,modifiers,scalar,repeat)=view_key_event(key,state,modifiers);
                    aluminos_browser_entry_v1_key(down,key,modifiers,scalar,repeat)
                }else{status}
            }
        }};
        // Resize is a geometry contract, not an ordinary rejected edit.
        // Never silently keep native and foreign viewport dimensions different.
        view_disposition(command,status)
    }
    pub fn overlay(owner:&BrowserOwner)->Result<(),u32> {
        let mut snapshot=Snapshot::empty();
        // SAFETY: exact C layout, writable call-local output, live owner frontend.
        let view=match owner.active_input_view() {Some(view)=>view,None=>{owner.clear_preedit();return Ok(());}};
        let status=unsafe{
            if view!=1 {aluminos_shell_v1_interaction_snapshot(view,&mut snapshot)}else{aluminos_browser_entry_v1_interaction_snapshot(&mut snapshot)}
        };
        if status==0 {owner.observe_editor(&snapshot);}
        let result=if status==12 {Ok(())}else if status==0 {
            if snapshot.preedit.size>4096 || (snapshot.preedit.size!=0&&snapshot.preedit.data.is_null()) {Err(15)}else{
                // SAFETY: trusted frontend snapshot owns this immutable range
                // until the release below. Native copying does not pump/reenter.
                let bytes=if snapshot.preedit.size==0 {&[]}else{unsafe{core::slice::from_raw_parts(snapshot.preedit.data,snapshot.preedit.size)}};
                owner.update_preedit(&snapshot,bytes)
            }
        }else if matches!(status,11|14) {owner.clear_preedit();Ok(())}else{Err(status)};
        // SAFETY: exact transferred callback/owner from genuine frontend, called
        // once outside every native mask/borrow, including rejected snapshots.
        if let Some(release)=snapshot.preedit.release {unsafe{release(snapshot.preedit.owner as *mut c_void)};}
        result
    }
}
#[cfg(not(test))]
pub use native::{dispatch,overlay,Snapshot};

#[cfg(test)]
mod switch_admission_tests {
    use super::*;
    #[test]
    fn motion_reports_merge_only_between_transition_and_device_boundaries() {
        use aluminos_input::Axis;
        let x=Event::Absolute{axis:Axis::X,position:100};
        let y=Event::Absolute{axis:Axis::Y,position:200};
        let next=Event::Absolute{axis:Axis::X,position:300};
        for barrier in [Event::Button{button:Button::Primary,pressed:true},
            Event::Button{button:Button::Primary,pressed:false},
            Event::Key{key:Key::LeftAlt,state:KeyState::Pressed},
            Event::Scroll{axis:Axis::Y,steps:1},Event::Resynchronize] {
            let mut batches=Batches::default();
            batches.batch(&[x,y]);batches.batch(&[next]);batches.batch(&[barrier]);
            batches.batch(&[y]);batches.batch(&[x]);batches.device_boundary();batches.batch(&[next]);
            assert_eq!(batches.0,alloc::vec![alloc::vec![x,y,next],alloc::vec![barrier],alloc::vec![y,x],alloc::vec![next]]);
        }
        let left=Event::Relative{axis:Axis::X,delta:-40};
        let right=Event::Relative{axis:Axis::X,delta:12};
        let wheel=Event::Scroll{axis:Axis::Y,steps:1};
        let mut relative=Batches::default();
        for event in [left,right,wheel,left,right] {relative.batch(&[event]);}
        relative.device_boundary();
        relative.batch(&[left]);
        assert_eq!(relative.0,alloc::vec![alloc::vec![left,right],alloc::vec![wheel],alloc::vec![left,right],alloc::vec![left]]);
        let mut batches=Batches::default();
        batches.batch(&[x,Event::Button{button:Button::Primary,pressed:true}]);
        batches.batch(&[y]);
        assert_eq!(batches.0.len(),2);
    }

    #[test]
    fn super_d_hides_then_restores_the_active_workspace() {
        let mut desktop = Desktop::new(640, 480).unwrap();
        let mut registry = Registry::new(1);
        let app = registry.create(&mut desktop, aluminos_desktop::shell::WindowRole::Browser,
            aluminos_scene::Rect { x: 0, y: 40, width: 320, height: 200 },
            aluminos_scene::Color::rgba(1, 2, 3, 255)).unwrap();
        let window = registry.window(app).unwrap();
        let mut seat = Seat::new();
        seat.enable_shell();
        let mut out = VecDeque::new();
        for visible in [false, true] {
            seat.batch_registered(&mut desktop, &mut registry, window, &[
                Event::Key { key: Key::LeftMeta, state: KeyState::Pressed },
                Event::Key { key: Key::Us('d'), state: KeyState::Pressed },
                Event::Key { key: Key::Us('d'), state: KeyState::Released },
                Event::Key { key: Key::LeftMeta, state: KeyState::Released },
            ], &mut out).unwrap();
            assert_eq!(desktop.input_bounds(window).is_some(), visible);
            assert!(!out.iter().any(|cmd| matches!(cmd, Command::ViewKey { key: Key::Us('d'), .. })));
        }
    }

    #[test]
    fn refused_snapshot_outcome_preserves_delivered_alt_and_pending_commands() {
        let mut desktop=Desktop::new(640,480).unwrap();let mut registry=Registry::new(1);
        let app=registry.create(&mut desktop,aluminos_desktop::shell::WindowRole::Browser,
            aluminos_scene::Rect{x:0,y:40,width:320,height:200},aluminos_scene::Color::rgba(1,2,3,255)).unwrap();
        let w=registry.window(app).unwrap();let mut seat=Seat::new();seat.enable_shell();let mut out=VecDeque::new();seat.focus_view(Some(w),w,&mut out);
        seat.batch_registered(&mut desktop,&mut registry,w,&[Event::Key{key:Key::LeftAlt,state:KeyState::Pressed}],&mut out).unwrap();
        let before=out.clone();
        assert!(!seat.switch_outcome(&mut desktop,w,Outcome{consumed:true,failure:Some(aluminos_desktop::Error::NoSpace),..Outcome::default()},&mut out).unwrap());
        assert_eq!(out,before);assert_eq!(seat.held,16);assert_eq!(seat.view_focus,Some(w));
        seat.batch_registered(&mut desktop,&mut registry,w,&[Event::Key{key:Key::LeftAlt,state:KeyState::Released}],&mut out).unwrap();
        assert_eq!(out.pop_back(),Some(Command::ViewKey{window:Some(w),key:Key::LeftAlt,state:KeyState::Released,modifiers:0}));
    }
}

#[cfg(test)]
mod pointer_admission_tests {
    use super::*;
    use aluminos_input::Axis;
    use aluminos_scene::{Color,Rect};
    fn setup()->(Desktop,WindowId,WindowId) {
        let mut desktop=Desktop::new(640,480).unwrap();
        let lower=desktop.add_window(Rect{x:0,y:40,width:300,height:200},Color::rgba(1,2,3,255)).unwrap();
        let upper=desktop.add_window(Rect{x:400,y:40,width:200,height:200},Color::rgba(4,5,6,255)).unwrap();
        desktop.batch(&[Event::Absolute{axis:Axis::X,position:10256},Event::Absolute{axis:Axis::Y,position:20523}]);
        desktop.focus_window(upper).unwrap();
        (desktop,lower,upper)
    }
    #[test]
    fn menu_receives_navigation_and_dismissal_does_not_leak_the_release() {
        let (mut desktop, _, primary) = setup();
        let mut seat = Seat::new();
        seat.enable_shell();
        let mut out = VecDeque::new();
        desktop.open_popup(41, aluminos_desktop::PopupParent::Desktop,
            Rect { x: 0, y: 0, width: 0, height: 0 }, 120, 80, 1).unwrap();
        desktop.ready_popup(41);
        let image = aluminos_scene::Frame::new(120, 80, 480).unwrap().freeze().unwrap();
        desktop.publish_popup(41, 1, image).unwrap();
        for (key, state) in [(Key::Tab, KeyState::Pressed), (Key::Tab, KeyState::Released), (Key::Escape, KeyState::Pressed)] {
            seat.batch(&mut desktop, primary, &[Event::Key { key, state }], &mut out).unwrap();
            assert!(out.contains(&Command::SurfaceKey { view: 41, key, state, modifiers: 0 }));
            assert_eq!(desktop.active_popup(), Some(41));
        }
        desktop.dismiss_popup(41).unwrap();
        out.clear();
        seat.batch(&mut desktop, primary, &[Event::Key { key: Key::Escape, state: KeyState::Released }], &mut out).unwrap();
        assert!(!out.iter().any(|cmd| matches!(cmd, Command::ViewKey { .. } | Command::SurfaceKey { .. })));
    }

    #[test]
    fn title_press_transfers_keyboard_focus_while_audio_osd_is_open() {
        let (mut desktop, lower, upper) = setup();
        desktop.open_overlay(40, Rect { x: 400, y: 380, width: 0, height: 0 }, 100, 40, 1, false).unwrap();
        let mut seat = Seat::new();
        seat.enable_shell();
        let mut out = VecDeque::new();
        seat.focus_view(Some(upper), upper, &mut out);
        out.clear();
        seat.batch(&mut desktop, upper, &[
            Event::Absolute { axis: Axis::Y, position: 7500 },
            Event::Button { button: Button::Primary, pressed: true },
            Event::Button { button: Button::Primary, pressed: false },
            Event::Key { key: Key::Tab, state: KeyState::Pressed },
        ], &mut out).unwrap();
        assert_eq!(desktop.focused(), Some(lower));
        assert!(out.contains(&Command::ViewFocus { window: Some(lower), active: true }));
        assert!(out.iter().any(|cmd| matches!(cmd, Command::ViewKey { window: Some(w), key: Key::Tab, .. } if *w == lower)));
        assert!(desktop.popup_bounds(40).is_some());
    }

    #[test]
    fn declined_raise_cannot_publish_app_focus_or_unpaired_pointer_edges() {
        let (mut desktop,lower,upper)=setup();let mut seat=Seat::new();seat.enable_shell();let mut out=VecDeque::new();
        seat.focus_view(Some(upper),lower,&mut out);out.clear();
        // The real Desktop still owns upper focus after a refused raise. Call
        // the post-Desktop routing boundary with that unchanged admission.
        seat.view_pointer(&desktop,lower,Some((Button::Primary,true)),None,&mut out);
        seat.view_pointer(&desktop,lower,Some((Button::Primary,false)),None,&mut out);
        assert!(out.is_empty());assert_eq!(seat.active_view(),Some(Some(upper)));
        assert_eq!(seat.buttons,0);assert_eq!(seat.view_capture,None);
        desktop.focus_window(lower).unwrap();
        seat.view_pointer(&desktop,lower,Some((Button::Primary,true)),None,&mut out);
        seat.view_pointer(&desktop,lower,Some((Button::Primary,false)),None,&mut out);
        let edges:Vec<_>=out.iter().filter_map(|c|match c {Command::ViewPointer{window,kind,buttons,..}if *kind<2=>Some((*window,*kind,*buttons)),_=>None}).collect();
        assert_eq!(edges,[(Some(lower),0,1),(Some(lower),1,0)]);
        assert_eq!(seat.active_view(),Some(Some(lower)));
    }
    #[test]
    fn declined_primary_raise_does_not_deliver_legacy_button_pair() {
        let (desktop,lower,_)=setup();let mut seat=Seat::new();let mut out=VecDeque::new();
        seat.pointer(&desktop,lower,Some((Button::Primary,true)),&mut out);
        seat.pointer(&desktop,lower,Some((Button::Primary,false)),&mut out);
        assert!(out.is_empty());assert_eq!(seat.buttons,0);
    }
    #[test]
    fn already_delivered_capture_keeps_release_when_focus_changes() {
        let (mut desktop,lower,upper)=setup();let mut seat=Seat::new();seat.enable_shell();let mut out=VecDeque::new();
        desktop.focus_window(lower).unwrap();seat.focus_view(Some(lower),lower,&mut out);out.clear();
        seat.view_pointer(&desktop,lower,Some((Button::Primary,true)),None,&mut out);
        desktop.focus_window(upper).unwrap();seat.focus_view(Some(upper),lower,&mut out);
        seat.view_pointer(&desktop,lower,Some((Button::Primary,false)),None,&mut out);
        let edges:Vec<_>=out.iter().filter_map(|c|match c {Command::ViewPointer{window,kind,buttons,..}if *kind<2=>Some((*window,*kind,*buttons)),_=>None}).collect();
        assert_eq!(edges,[(Some(lower),0,1),(Some(lower),1,0)]);assert_eq!(seat.buttons,0);
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;
    #[test]
    fn lock_leds_toggle_on_presses_only_and_keep_independent_bits() {
        let mut s=Seat::new();assert_eq!(s.lock_leds(),0);
        for (key,mask) in [(Key::NumLock,1),(Key::CapsLock,3),(Key::ScrollLock,7)] {
            s.key(key,KeyState::Pressed);assert_eq!(s.lock_leds(),mask);
            s.key(key,KeyState::Repeat);s.key(key,KeyState::Released);assert_eq!(s.lock_leds(),mask);
        }
        s.key(Key::CapsLock,KeyState::Pressed);assert_eq!(s.lock_leds(),5);
        s.key(Key::NumLock,KeyState::Pressed);s.key(Key::ScrollLock,KeyState::Pressed);assert_eq!(s.lock_leds(),0);
    }
    #[test]
    fn native_keys_preserve_text_and_shortcut_semantics() {
        assert_eq!(view_key_event(Key::Us('u'),KeyState::Pressed,0),(1,0x55,0,'u' as u32,0));
        assert_eq!(view_key_event(Key::Us('u'),KeyState::Pressed,1),(1,0x55,4,'U' as u32,0));
        assert_eq!(view_key_event(Key::Us('u'),KeyState::Pressed,4),(1,0x55,2,0,0));
    }
    #[test]
    fn shutdown_requires_control_alt_delete_press() {
        for modifiers in [0,4,8] {
            assert!(!requests_shutdown(Command::Key{key:Key::Delete,state:KeyState::Pressed,modifiers}));
        }
        assert!(!requests_shutdown(Command::Key{key:Key::Delete,state:KeyState::Released,modifiers:12}));
        for command in [Command::Key{key:Key::Delete,state:KeyState::Pressed,modifiers:12},
            Command::ViewKey{window:None,key:Key::Delete,state:KeyState::Pressed,modifiers:12},
            Command::SurfaceKey{view:2,key:Key::Delete,state:KeyState::Pressed,modifiers:12}] {assert!(requests_shutdown(command));}
    }
}
