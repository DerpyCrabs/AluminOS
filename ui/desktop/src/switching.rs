//! Transient Alt+Tab selection over the one native lifecycle registry.
//!
//! The seat owns delivered key state. On `capture_started` it must release its
//! delivered Alt/Shift edges before queuing `focus`, then consume captured
//! edges. `restore_modifiers` requests fresh presses on the current target.
use crate::dwm_ffi as ffi;
use crate::{Desktop, Error, WindowId, shell::Registry};
use aluminos_input::{Event, Key, KeyState};

pub const SHIFT: u16 = 3;
pub const ALT: u16 = 48;
pub const PARTICIPANTS: u16 = SHIFT | ALT;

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

#[derive(Default)]
pub struct WindowSwitch {
    owner: Option<ffi::Owner>,
    captured: bool,
    cycling: bool,
    pending_reset: bool,
    rejected_tab: bool,
}
fn modifier(key: Key) -> u16 {
    match key {
        Key::LeftShift => 1,
        Key::RightShift => 2,
        Key::LeftControl => 4,
        Key::RightControl => 8,
        Key::LeftAlt => 16,
        Key::RightAlt => 32,
        Key::LeftMeta => 64,
        Key::RightMeta => 128,
        _ => 0,
    }
}

impl WindowSwitch {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn capturing(&self) -> bool {
        self.captured
    }
    pub fn active(&self) -> bool {
        self.cycling
    }

    pub fn external_focus(&mut self) {
        if let Some(owner) = &self.owner {
            ffi::dwm_switch(owner.0, 260, 0);
        }
    }
    pub fn reset(&mut self) {
        if let Some(owner) = &self.owner {
            ffi::dwm_switch(owner.0, 262, 0);
        }
        self.pending_reset |= self.cycling;
        self.captured = false;
        self.cycling = false;
    }
    pub fn reconcile(&mut self, registry: &mut Registry, desktop: &mut Desktop) -> Outcome {
        self.dispatch(registry, desktop, 261, 0, |a, b| ffi::dwm_copy(a, b))
    }
    pub fn event(
        &mut self,
        registry: &mut Registry,
        desktop: &mut Desktop,
        event: Event,
    ) -> Outcome {
        self.event_with_copy(registry, desktop, event, |a, b| ffi::dwm_copy(a, b))
    }
    fn event_with_copy(
        &mut self,
        registry: &mut Registry,
        desktop: &mut Desktop,
        event: Event,
        copy: impl FnOnce(u64, u64) -> bool,
    ) -> Outcome {
        let (key, state) = match event {
            Event::Key { key, state } => {
                let code = match key {
                    Key::Tab => 256,
                    Key::Escape => 257,
                    _ => u32::from(modifier(key)),
                };
                (
                    code,
                    match state {
                        KeyState::Pressed => 1,
                        KeyState::Released => 0,
                        KeyState::Repeat => 2,
                    },
                )
            }
            Event::Resynchronize => (259, 0),
            _ => (258, 0),
        };
        if key == 256 && self.rejected_tab {
            if state == 0 {
                self.rejected_tab = false
            }
            return Outcome {
                consumed: true,
                ..Default::default()
            };
        }
        self.dispatch(registry, desktop, key, state, copy)
    }
    fn dispatch(
        &mut self,
        registry: &mut Registry,
        desktop: &mut Desktop,
        key: u32,
        state: u32,
        copy: impl FnOnce(u64, u64) -> bool,
    ) -> Outcome {
        // The gesture owns key edges and the frozen cycle order. It reads
        // live windows only when starting, advancing or finishing a cycle.
        let mut outcome = Outcome::default();
        let change = (|| {
            let h = match &self.owner {
                Some(owner) => owner.0,
                None => self.owner.insert(ffi::Owner::new(1, 1, 1)?).0,
            };
            if self.cycling || self.pending_reset || (key == 256 && state != 0) {
                registry.bind(desktop)?;
                if !copy(desktop.handle, h) {
                    return Err(Error::NoSpace);
                }
            }
            let r = ffi::dwm_switch(h, key, state);
            self.pending_reset = key == 259 && self.cycling;
            self.captured = r.captured;
            self.cycling = r.cycling;
            outcome.consumed = r.consumed;
            outcome.capture_started = r.started;
            outcome.restore_modifiers = r.modifiers as u16;
            if r.failed {
                return Err(Error::NoSpace);
            }
            if r.changed {
                desktop.commit_state(h)?;
                desktop.sync_windows()?;
            }
            outcome.changed = r.changed;
            outcome.focus = crate::window(r.focus);
            Ok(())
        })();
        if let Err(e) = change {
            if key == 256 && state != 0 && !outcome.consumed {
                self.rejected_tab = true;
                outcome.consumed = true;
            }
            outcome.failure = Some(e);
        }
        outcome
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::WindowRole;
    use alloc::vec::Vec;
    use aluminos_input::{Axis, Button, InputSink};
    use aluminos_scene::{Color, Rect};
    #[test]
    fn allocation_failure_consumes_only_tab_pair_without_focus_or_modifier_capture() {
        let mut desktop = Desktop::new(640, 480).unwrap();
        let mut registry = Registry::new(1);
        registry
            .create(
                &mut desktop,
                WindowRole::Browser,
                Rect {
                    x: 0,
                    y: 40,
                    width: 320,
                    height: 200,
                },
                Color::rgba(1, 2, 3, 255),
            )
            .unwrap();
        registry
            .create(
                &mut desktop,
                WindowRole::Browser,
                Rect {
                    x: 0,
                    y: 40,
                    width: 320,
                    height: 200,
                },
                Color::rgba(4, 5, 6, 255),
            )
            .unwrap();
        desktop.batch(&[
            Event::Absolute {
                axis: Axis::X,
                position: 1025,
            },
            Event::Absolute {
                axis: Axis::Y,
                position: 8209,
            },
            Event::Button {
                button: Button::Primary,
                pressed: true,
            },
        ]);
        let capture = desktop.pointer_capture();
        assert!(capture.is_some());
        let order = desktop.ordered_window_ids().collect::<Vec<_>>();
        let original = desktop.focused();
        let mut gesture = WindowSwitch::new();
        gesture.event(
            &mut registry,
            &mut desktop,
            Event::Key {
                key: Key::LeftAlt,
                state: KeyState::Pressed,
            },
        );
        let result = gesture.event_with_copy(
            &mut registry,
            &mut desktop,
            Event::Key {
                key: Key::Tab,
                state: KeyState::Pressed,
            },
            |_, _| false,
        );
        assert_eq!(result.failure, Some(Error::NoSpace));
        assert!(result.consumed);
        assert!(!result.capture_started);
        assert_eq!(desktop.focused(), original);
        assert!(!gesture.capturing());
        assert_eq!(desktop.pointer_capture(), capture);
        assert_eq!(desktop.ordered_window_ids().collect::<Vec<_>>(), order);
        assert!(
            gesture
                .event(
                    &mut registry,
                    &mut desktop,
                    Event::Key {
                        key: Key::Tab,
                        state: KeyState::Released
                    }
                )
                .consumed
        );
        assert!(
            !gesture
                .event(
                    &mut registry,
                    &mut desktop,
                    Event::Key {
                        key: Key::LeftAlt,
                        state: KeyState::Released
                    }
                )
                .consumed
        );
    }
}
