//! Transient Alt+Tab selection over the one native lifecycle registry.
//!
//! The seat owns delivered key state. On `capture_started` it must release its
//! delivered Alt/Shift edges before queuing `focus`, then consume captured
//! edges. `restore_modifiers` requests fresh presses on the current target.
use alloc::vec::Vec;
use aluminos_input::{Event, Key, KeyState};
use crate::{Desktop, Error, WindowId, shell::{AppWindowId, Registry, WindowRole}};

pub const SHIFT: u16 = 3;
pub const ALT: u16 = 48;
pub const PARTICIPANTS: u16 = SHIFT | ALT;
const OTHER_MODIFIERS: u16 = 4 | 8 | 64 | 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub consumed: bool,
    pub capture_started: bool,
    pub focus: Option<WindowId>,
    pub changed: bool,
    pub restore_modifiers: u16,
    /// Allocation failure consumes the Tab pair without changing focus or
    /// taking modifier ownership. The seat can continue ordinary Alt release.
    pub failure: Option<Error>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Candidate { app: AppWindowId, window: WindowId }
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Edge { #[default] Up, Forwarded, Owned }

#[derive(Default)]
pub struct WindowSwitch {
    physical: u16,
    muted: u16,
    captured: bool,
    cycling: bool,
    cancelled: bool,
    reset_pending: bool,
    external_pending: bool,
    tab: Edge,
    escape: Edge,
    candidates: Vec<Candidate>,
    position: Option<usize>,
    origin: Option<Candidate>,
    preview: Option<WindowId>,
}

fn modifier(key: Key) -> u16 {
    match key {
        Key::LeftShift => 1, Key::RightShift => 2,
        Key::LeftControl => 4, Key::RightControl => 8,
        Key::LeftAlt => 16, Key::RightAlt => 32,
        Key::LeftMeta => 64, Key::RightMeta => 128, _ => 0,
    }
}

impl WindowSwitch {
    pub fn new() -> Self { Self::default() }
    pub fn capturing(&self) -> bool { self.captured }
    pub fn active(&self) -> bool { self.cycling }
    /// A composition/UI focus transition must cancel a held gesture without
    /// the next key restoring focus over the newly authoritative seat target.
    pub fn external_focus(&mut self) {
        self.external_pending |= self.cycling || self.reset_pending;
    }

    pub fn reconcile(&mut self, registry:&mut Registry, desktop:&mut Desktop) -> Outcome {
        let mut result=Outcome::default();
        if self.reset_pending {
            let external=self.external_pending || desktop.focused()!=self.preview;
            self.finish(registry,desktop,true,external,&mut result);
            if self.external_pending {result.focus=None;}
            self.reset_pending=false;
        }
        if self.external_pending || (self.cycling && desktop.focused()!=self.preview) {
            if self.cycling {self.finish(registry,desktop,false,true,&mut result);}
            if self.external_pending {result.focus=None;}
            self.cancelled=true;self.external_pending=false;
        }
        result
    }


    fn eligible(registry: &Registry, desktop: &Desktop, candidate: Candidate) -> bool {
        registry.live().any(|(app, _, window, role, closing)|
            app == candidate.app && window == candidate.window && !closing
                && role != WindowRole::Shell && desktop.bounds(window).is_some())
    }

    fn snapshot(&mut self, registry: &Registry, desktop: &Desktop,
        reserve: impl FnOnce(&mut Vec<Candidate>, usize) -> Result<(), Error>) -> Result<(), Error> {
        let eligible = || registry.ordered_live(desktop).rev()
            .map(|(app, _, window, _, _)| Candidate { app, window });
        let mut candidates = Vec::new();
        reserve(&mut candidates, eligible().count())?;
        candidates.extend(eligible());
        let position = candidates.iter().position(|item| Some(item.window) == desktop.focused());
        self.origin = position.map(|index| candidates[index]).filter(|candidate|Self::eligible(registry,desktop,*candidate));
        self.position = position;
        self.candidates = candidates;
        self.cycling = true;
        self.preview = desktop.focused();
        Ok(())
    }

    fn advance(&mut self, registry: &mut Registry, desktop: &mut Desktop, reverse: bool)
        -> Result<Option<WindowId>, Error> {
        let count = self.candidates.len();
        // At most the original snapshot length, including retired/closing gaps.
        for distance in 1..=count {
            let index = match self.position {
                Some(index) if reverse => (index + count - distance) % count,
                Some(index) => (index + distance) % count,
                None if reverse => count - distance,
                None => distance - 1,
            };
            let candidate = self.candidates[index];
            if !Self::eligible(registry, desktop, candidate) { continue; }
            registry.focus(desktop, candidate.app)?;
            self.position = Some(index);
            self.preview = Some(candidate.window);
            return Ok(Some(candidate.window));
        }
        Ok(None)
    }

    fn clear_snapshot(&mut self) {
        self.candidates.clear(); self.position = None; self.origin = None; self.preview=None; self.cycling = false;
    }

    fn finish(&mut self, registry:&mut Registry, desktop:&mut Desktop, cancel:bool, external:bool, result:&mut Outcome) {
        let current=desktop.focused();
        let selected=if cancel {self.origin} else {self.candidates.iter().copied().find(|c|Some(c.window)==current)};
        let selected=selected.filter(|c|Self::eligible(registry,desktop,*c))
            .or_else(||self.origin.filter(|c|Self::eligible(registry,desktop,*c)))
            .or_else(||self.candidates.iter().copied().find(|c|Self::eligible(registry,desktop,*c)));
        match desktop.restore_switch_order(self.candidates.iter().map(|c|c.window)) {
            Ok(changed)=>result.changed|=changed,Err(error)=>result.failure=Some(error),
        }
        // An asynchronous native focus is authoritative, including a newly
        // created window that was deliberately absent from this gesture.
        let target=if external {current} else {selected.map(|c|c.window)};
        if let Some(window)=target.filter(|&window|desktop.bounds(window).is_some()) {
            if desktop.focused()!=Some(window) || desktop.ordered_window_ids().next_back()!=Some(window) {
                match desktop.focus_window(window) {Ok(())=>result.changed=true,Err(error)=>result.failure=Some(error)}
            }
            result.focus=desktop.focused();
        }
        self.clear_snapshot();
    }

    /// Caller first releases delivered input state on output/loss transitions.
    /// Owned Tab/Escape releases and old physical modifier releases stay muted,
    /// so a late hardware release cannot appear in a new target without a press.
    pub fn reset(&mut self) {
        self.muted |= self.physical; self.physical = 0; self.captured = false;
        self.reset_pending|=self.cycling;self.cycling=false;self.cancelled=false;
    }

    pub fn event(&mut self, registry: &mut Registry, desktop: &mut Desktop, event: Event) -> Outcome {
        self.event_with_reserve(registry, desktop, event, |items, count|
            items.try_reserve_exact(count).map_err(|_| Error::NoSpace))
    }

    fn event_with_reserve(&mut self, registry: &mut Registry, desktop: &mut Desktop, event: Event,
        reserve: impl FnOnce(&mut Vec<Candidate>, usize) -> Result<(), Error>) -> Outcome {
        let mut result = self.reconcile(registry,desktop);
        let Event::Key { key, state } = event else {
            if matches!(event, Event::Resynchronize) { self.reset(); }
            else if self.cycling {self.finish(registry,desktop,false,false,&mut result);self.cancelled=true;}
            return result;
        };
        let bit = modifier(key);
        if bit != 0 {
            if self.muted & bit != 0 {
                if state != KeyState::Pressed {
                    if state == KeyState::Released {
                        self.muted &= !bit;
                        if self.physical & ALT == 0 && self.muted & ALT == 0 {self.cancelled=false;}
                    }
                    result.consumed = true; return result;
                }
                self.muted &= !bit;
            }
            if state == KeyState::Released { self.physical &= !bit; }
            else { self.physical |= bit; }
            if bit & ALT != 0 && self.physical & ALT == 0 {self.cancelled=false;}
            if self.captured && bit & PARTICIPANTS != 0 {
                result.consumed = true;
                if self.physical & ALT == 0 {
                    if self.cycling {self.finish(registry,desktop,false,false,&mut result);}
                    self.captured = false;self.cancelled=false;
                    result.restore_modifiers = self.physical & SHIFT;
                }
                return result;
            }
            if self.captured {
                if self.cycling {self.finish(registry,desktop,false,false,&mut result);}
                self.captured = false;self.cancelled=true;
                result.restore_modifiers = self.physical & PARTICIPANTS;
            }
            return result;
        }
        if key == Key::Tab {
            if state == KeyState::Released {
                result.consumed = self.tab == Edge::Owned; self.tab = Edge::Up; return result;
            }
            if self.tab == Edge::Forwarded || self.physical & ALT == 0
                || self.physical & OTHER_MODIFIERS != 0 || self.escape == Edge::Forwarded || self.cancelled {
                if self.tab != Edge::Owned { self.tab = Edge::Forwarded; }
                result.consumed = self.tab == Edge::Owned || self.captured;
                if result.consumed {self.tab=Edge::Owned;}
                return result;
            }
            self.tab = Edge::Owned; result.consumed = true;
            if !self.cycling {
                if let Err(error) = self.snapshot(registry, desktop, reserve) {
                    result.failure = Some(error); return result;
                }
            }
            result.capture_started = !self.captured;
            self.captured = true;
            let before = desktop.focused();
            match self.advance(registry, desktop, self.physical & SHIFT != 0) {
                Ok(focus) => {result.focus = focus;result.changed|=focus.is_some();},
                Err(error) => {
                    result.failure = Some(error);
                    if desktop.focused() != before { result.focus = desktop.focused(); }
                }
            }
            return result;
        }
        if key == Key::Escape {
            if state == KeyState::Released {
                result.consumed = self.escape == Edge::Owned; self.escape = Edge::Up; return result;
            }
            if self.escape == Edge::Owned { result.consumed = true; return result; }
            if self.captured && self.escape != Edge::Forwarded {
                self.escape = Edge::Owned; result.consumed = true;
                if self.cycling {self.finish(registry,desktop,true,false,&mut result);}
                self.cancelled=true;
                return result;
            }
            self.escape = Edge::Forwarded;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_scene::{Rect, Color};
    use aluminos_input::{InputSink,Axis,Button};
    #[test]
    fn allocation_failure_consumes_only_tab_pair_without_focus_or_modifier_capture() {
        let mut desktop = Desktop::new(640,480).unwrap(); let mut registry = Registry::new(1);
        registry.create(&mut desktop,WindowRole::Browser,Rect{x:0,y:40,width:320,height:200},Color::rgba(1,2,3,255)).unwrap();
        registry.create(&mut desktop,WindowRole::Browser,Rect{x:0,y:40,width:320,height:200},Color::rgba(4,5,6,255)).unwrap();
        desktop.batch(&[Event::Absolute{axis:Axis::X,position:1025},Event::Absolute{axis:Axis::Y,position:8209},Event::Button{button:Button::Primary,pressed:true}]);
        let capture=desktop.pointer_capture();assert!(capture.is_some());
        let order=desktop.ordered_window_ids().collect::<Vec<_>>();
        let original=desktop.focused();let mut gesture=WindowSwitch::new();
        gesture.event(&mut registry,&mut desktop,Event::Key{key:Key::LeftAlt,state:KeyState::Pressed});
        let result=gesture.event_with_reserve(&mut registry,&mut desktop,Event::Key{key:Key::Tab,state:KeyState::Pressed},|_,_|Err(Error::NoSpace));
        assert_eq!(result.failure,Some(Error::NoSpace));assert!(result.consumed);assert!(!result.capture_started);
        assert_eq!(desktop.focused(),original);assert!(!gesture.capturing());
        assert_eq!(desktop.pointer_capture(),capture);assert_eq!(desktop.ordered_window_ids().collect::<Vec<_>>(),order);
        assert!(gesture.event(&mut registry,&mut desktop,Event::Key{key:Key::Tab,state:KeyState::Released}).consumed);
        assert!(!gesture.event(&mut registry,&mut desktop,Event::Key{key:Key::LeftAlt,state:KeyState::Released}).consumed);
    }
}
