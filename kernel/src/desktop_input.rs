//! Desktop transactions and scalar input routing.
use crate::derpl_bridge::input_router as ir;
use alloc::{collections::VecDeque, vec::Vec};
use aluminos_desktop::{
    Desktop, WindowId,
    shell::{self, AppWindowId, Registry, WindowRole},
};
#[cfg(test)]
use aluminos_input::Button;
use aluminos_input::{Axis, Event, InputSink, Key, KeyState, MediaKey};

fn id(window: Option<WindowId>) -> u64 {
    window.map_or(0, WindowId::raw)
}
fn window(raw: u64) -> Option<WindowId> {
    (raw != 0).then(|| WindowId::from_raw(raw))
}

macro_rules! key_codes {
    ($($name:ident => $code:ident),+ $(,)?) => {
        fn encode_key(key: Key) -> (u32, u32) {
            match key {
                Key::Us(c) => (ir::US, c as u32),
                Key::Function(n) => (ir::FUNCTION, n.into()),
                Key::Media(m) => (ir::MEDIA, m as u32),
                $(Key::$name => (ir::$code, 0),)+
            }
        }

        fn decode_key(key: u32, label: u32) -> Key {
            use MediaKey::*;
            match key {
                ir::US => Key::Us(char::from_u32(label).expect("US scalar")),
                ir::FUNCTION => Key::Function(label as u8),
                ir::MEDIA => Key::Media([VolumeUp, VolumeDown, Mute, NextTrack, PreviousTrack,
                    FastForward, PlayPause, Stop, BrightnessUp, BrightnessDown][label as usize]),
                $(ir::$code => Key::$name,)+
                _ => unreachable!("unknown router key"),
            }
        }
    };
}

key_codes! {
    Escape => ESCAPE, Backspace => BACKSPACE, Tab => TAB, Enter => ENTER,
    LeftShift => LEFT_SHIFT, RightShift => RIGHT_SHIFT, LeftControl => LEFT_CONTROL,
    RightControl => RIGHT_CONTROL, LeftAlt => LEFT_ALT, RightAlt => RIGHT_ALT,
    LeftMeta => LEFT_META, RightMeta => RIGHT_META, CapsLock => CAPS_LOCK,
    NumLock => NUM_LOCK, ScrollLock => SCROLL_LOCK, Up => UP, Down => DOWN,
    Left => LEFT, Right => RIGHT, Home => HOME, End => END, PageUp => PAGE_UP,
    PageDown => PAGE_DOWN, Insert => INSERT, Delete => DELETE,
    Power => POWER, Sleep => SLEEP, Wake => WAKE,
}

fn encode_state(state: KeyState) -> u32 {
    match state {
        KeyState::Pressed => ir::PRESS,
        KeyState::Released => ir::RELEASE,
        KeyState::Repeat => ir::REPEAT,
    }
}

fn encode_event(event: Event) -> ir::RouterEvent {
    let mut e = ir::RouterEvent::default();
    e.tag = match event {
        Event::Key { key, state } => {
            (e.key, e.label) = encode_key(key);
            e.state = encode_state(state);
            ir::KEY_EVENT
        }
        Event::Button { button, pressed } => {
            e.button = 1 << (button as u32);
            e.down = pressed;
            ir::BUTTON
        }
        Event::Scroll { axis, steps } | Event::ScrollPrecise { axis, units: steps } => {
            e.vertical = axis == Axis::Y;
            e.delta = steps;
            if matches!(event, Event::ScrollPrecise { .. }) { ir::PRECISE } else { ir::SCROLL }
        }
        Event::Absolute { .. } => ir::ABSOLUTE,
        Event::Relative { .. } => ir::RELATIVE,
        Event::Pen { .. } => ir::PEN,
        Event::Resynchronize => ir::RESYNC,
    };
    e
}

fn scan(events: &[Event]) -> ir::RouterRange {
    let mut range = ir::RouterRange::default();
    for &event in events {
        ir::scan(&mut range, encode_event(event).tag);
    }
    range
}

pub fn shell_redraw(events: &[Event]) -> bool {
    events.iter().any(|&e| ir::shell_redraw(encode_event(e).tag))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn browser_modifiers(system: u32) -> u32 {
    ir::browser_modifiers(system)
}

#[cfg(test)]
pub fn system_key(key: Key) -> (u32, u32) {
    let (code, label) = encode_key(key);
    (ir::system_key(code), if code == ir::US { label } else { 0 })
}

pub fn browser_key(key: Key) -> u32 {
    let (key, label) = encode_key(key);
    ir::browser_key(key, label)
}

pub fn view_key_event(key: Key, state: KeyState, system: u32) -> (u32, u32, u32, u32, u32) {
    let (key, label) = encode_key(key);
    let e = ir::view_key_event(key, label, encode_state(state), system);
    (e.down, e.code, e.modifiers, e.scalar, e.repeat)
}

fn size(s: ir::RouterSize) -> Option<(u32, u32)> {
    (s.width != 0).then_some((s.width, s.height))
}

#[allow(dead_code)]
pub fn view_content_size(width: u32, outer_height: u32) -> Option<(u32, u32)> {
    size(ir::view_content_size(width, outer_height))
}

pub fn view_content_size_with_title(width: u32, outer_height: u32, title_height: u32) -> Option<(u32, u32)> {
    size(ir::view_content_size_with_title(width, outer_height, title_height))
}

#[cfg(test)]
pub fn preedit_font_size(height: i32) -> Option<u16> {
    let size = ir::preedit_font_size(height);
    (size != 0).then_some(size)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    SurfacePointer {
        view: u64,
        configure: u64,
        kind: u32,
        x: i32,
        y: i32,
        button: u32,
        buttons: u32,
        modifiers: u32,
        dx: i32,
        dy: i32,
    },
    SurfaceFocus {
        view: u64,
        active: bool,
    },
    SurfaceKey {
        view: u64,
        key: Key,
        state: KeyState,
        modifiers: u32,
    },
    ViewResize {
        window: WindowId,
        generation: u64,
        width: u32,
        height: u32,
    },
    ViewFocus {
        window: Option<WindowId>,
        active: bool,
    },
    ViewPointer {
        window: Option<WindowId>,
        configure: u64,
        kind: u32,
        x: i32,
        y: i32,
        button: u32,
        buttons: u32,
        modifiers: u32,
        dx: i32,
        dy: i32,
    },
    ViewKey {
        window: Option<WindowId>,
        key: Key,
        state: KeyState,
        modifiers: u32,
    },
    Focus(bool),
    Resize {
        width: u32,
        height: u32,
    },
    Pointer {
        kind: u32,
        x: i32,
        y: i32,
        button: u32,
        buttons: u32,
        modifiers: u32,
    },
    Key {
        key: Key,
        state: KeyState,
        modifiers: u32,
    },
    Wheel {
        precise: bool,
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
        buttons: u32,
        modifiers: u32,
    },
}
impl Command {
    fn tag(self) -> u32 {
        match self {
            Self::SurfacePointer { .. } => ir::SURFACE_POINTER,
            Self::SurfaceFocus { .. } => ir::SURFACE_FOCUS,
            Self::SurfaceKey { .. } => ir::SURFACE_KEY,
            Self::ViewResize { .. } => ir::VIEW_RESIZE,
            Self::ViewFocus { .. } => ir::VIEW_FOCUS,
            Self::ViewPointer { .. } => ir::VIEW_POINTER,
            Self::ViewKey { .. } => ir::VIEW_KEY,
            Self::Focus(_) => ir::FOCUS,
            Self::Resize { .. } => ir::RESIZE,
            Self::Pointer { .. } => ir::POINTER,
            Self::Key { .. } => ir::KEY,
            Self::Wheel { .. } => ir::WHEEL,
        }
    }

    // Fields read by the queue and shortcut predicates.
    fn fields(self) -> ir::RouterCommand {
        let mut c = ir::RouterCommand { tag: self.tag(), ..Default::default() };
        match self {
            Self::Key { key, state, modifiers }
            | Self::ViewKey { key, state, modifiers, .. }
            | Self::SurfaceKey { key, state, modifiers, .. } => {
                (c.key, c.label) = encode_key(key);
                c.state = encode_state(state);
                c.modifiers = modifiers;
            }
            Self::ViewPointer { window, configure, kind, buttons, modifiers, .. } => {
                (c.target, c.configure, c.kind, c.buttons, c.modifiers) =
                    (id(window), configure, kind, buttons, modifiers);
            }
            Self::SurfacePointer { view, configure, kind, buttons, modifiers, .. } => {
                (c.target, c.configure, c.kind, c.buttons, c.modifiers) =
                    (view, configure, kind, buttons, modifiers);
            }
            Self::Pointer { kind, .. } => c.kind = kind,
            _ => {}
        }
        c
    }

    fn decode(c: ir::RouterCommand) -> Self {
        let ir::RouterCommand {
            tag,
            target,
            configure,
            kind,
            x,
            y,
            dx,
            dy,
            button,
            buttons,
            modifiers,
            width,
            height,
            active,
            ..
        } = c;
        match tag {
            ir::SURFACE_POINTER => {
                Self::SurfacePointer { view: target, configure, kind, x, y, button, buttons, modifiers, dx, dy }
            }
            ir::VIEW_POINTER => Self::ViewPointer {
                window: window(target),
                configure,
                kind,
                x,
                y,
                button,
                buttons,
                modifiers,
                dx,
                dy,
            },
            ir::POINTER => Self::Pointer { kind, x, y, button, buttons, modifiers },
            ir::WHEEL => Self::Wheel { precise: kind == 6, x, y, dx, dy, buttons, modifiers },
            ir::SURFACE_FOCUS => Self::SurfaceFocus { view: target, active },
            ir::VIEW_FOCUS => Self::ViewFocus { window: window(target), active },
            ir::FOCUS => Self::Focus(active),
            ir::RESIZE => Self::Resize { width, height },
            ir::VIEW_RESIZE => {
                Self::ViewResize { window: WindowId::from_raw(target), generation: configure, width, height }
            }
            ir::SURFACE_KEY | ir::VIEW_KEY | ir::KEY => {
                let key = decode_key(c.key, c.label);
                let state = match c.state {
                    ir::PRESS => KeyState::Pressed,
                    ir::RELEASE => KeyState::Released,
                    ir::REPEAT => KeyState::Repeat,
                    _ => unreachable!("unknown key state"),
                };
                match tag {
                    ir::SURFACE_KEY => Self::SurfaceKey { view: target, key, state, modifiers },
                    ir::VIEW_KEY => Self::ViewKey { window: window(target), key, state, modifiers },
                    _ => Self::Key { key, state, modifiers },
                }
            }
            _ => unreachable!("unknown router command"),
        }
    }
}

pub fn requests_shutdown(command: Command) -> bool {
    ir::requests_shutdown(command.fields())
}
pub fn requests_usb_diagnostic(command: Command) -> bool {
    ir::requests_usb_diagnostic(command.fields())
}
pub fn requests_usb_watch(command: Command) -> bool {
    ir::requests_usb_watch(command.fields())
}
pub fn requests_usb_reconnect(command: Command) -> bool {
    ir::requests_usb_reconnect(command.fields())
}
pub fn requests_usb_write_watch(command: Command) -> bool {
    ir::requests_usb_write_watch(command.fields())
}
pub fn requests_usb_timeout_probe(command: Command) -> bool {
    ir::requests_usb_timeout_probe(command.fields())
}

pub fn pointer_matches_configure(command: Command, applied: u64) -> bool {
    ir::command_matches_configure(command.fields(), applied)
}

fn emit(out: &mut VecDeque<Command>, batch: &ir::RouterCommandBatch) {
    if batch.filter != 0 {
        out.retain(|c| ir::retain_command(batch.filter, c.fields()));
    }
    for &c in &batch.commands[..batch.count] {
        let len = out.len();
        if matches!(c.tag, ir::VIEW_POINTER | ir::SURFACE_POINTER)
            && let Some(last) = out.back_mut()
            && ir::can_coalesce_move(len, last.fields(), c)
        {
            *last = Command::decode(c);
        } else {
            out.push_back(Command::decode(c));
        }
    }
}

fn bounds(desktop: &Desktop, window: Option<WindowId>) -> ir::RouterBounds {
    let Some(w) = window else { return Default::default() };
    let Some(rect) = desktop.content_bounds(w) else { return Default::default() };
    ir::RouterBounds {
        valid: true,
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        configure: desktop.input_configure(w).unwrap_or_default(),
    }
}

fn context(desktop: &Desktop, primary: Option<WindowId>, e: ir::RouterEvent) -> ir::RouterDesktop {
    let s = ir::snapshot();
    let popup = desktop.active_popup().unwrap_or_default();
    let owner = if e.state == ir::PRESS { popup } else { s.menu_navigation_owners[usize::from(e.key == ir::TAB)] };
    let point = desktop.pointer();
    ir::RouterDesktop {
        primary: id(primary),
        focused: id(desktop.focused()),
        popup,
        menu: desktop.menu_views().next().is_some(),
        owner_live: owner != 0 && desktop.popup_bounds(owner).is_some(),
        restore_surface_live: s.restore_surface != 0 && desktop.decoration_origin(s.restore_surface).is_some(),
        restore_window_live: window(s.restore_window).and_then(|w| desktop.input_bounds(w)).is_some(),
        pointer: point.is_some(),
        popup_hit: point.and_then(|p| desktop.popup_hit(p)).unwrap_or_default(),
        ..Default::default()
    }
}

fn pointer_context(desktop: &Desktop, primary: Option<WindowId>, e: ir::RouterEvent) -> ir::RouterDesktop {
    let mut d = ir::RouterDesktop {
        primary: id(primary),
        focused: id(desktop.focused()),
        capture: id(desktop.pointer_capture()),
        content: bounds(desktop, primary),
        popup: desktop.active_popup().unwrap_or_default(),
        ..Default::default()
    };
    let Some(p) = desktop.pointer() else { return d };
    d.pointer = true;
    d.x = p.x;
    d.y = p.y;
    d.interactive = desktop.shell_interactive_hit(p);
    let s = ir::snapshot();
    if !s.shell_mode {
        return d;
    }
    d.popup_hit = desktop.popup_hit(p).unwrap_or_default();
    if let Some((_, view, action, _)) = desktop.decoration_hit(p) {
        d.decoration = view;
        d.action = action;
    }
    let surface = ir::surface_target(d, e);
    if surface != 0 {
        if let Some((x, y)) = desktop
            .popup_bounds(surface)
            .map(|r| (r.x, r.y))
            .or_else(|| desktop.decoration_origin(surface).map(|p| (p.x, p.y)))
        {
            d.surface = ir::RouterBounds {
                valid: true,
                x,
                y,
                configure: desktop
                    .popup_configure(surface)
                    .or_else(|| desktop.decoration_configure(surface))
                    .unwrap_or_default(),
                ..Default::default()
            };
        }
    } else {
        let hit = desktop.window_at(p);
        d.window = id(hit);
        d.waiting = hit.is_some_and(|w| desktop.waiting_for_group_frame(w));
        d.hit = bounds(desktop, hit);
        d.capture_live = window(s.captured_window).and_then(|w| desktop.input_bounds(w)).is_some();
        d.captured = bounds(desktop, window(s.captured_window));
        d.previous = bounds(desktop, window(s.inside_window));
    }
    d
}

pub struct Seat {
    candidates: Vec<(AppWindowId, WindowId)>,
}

impl Default for Seat {
    fn default() -> Self {
        let seat = Self::new();
        // Default starts unfocused. A button update without coordinates only syncs focus.
        let desktop = ir::RouterDesktop { primary: 1, ..Default::default() };
        let event = ir::RouterEvent { tag: ir::BUTTON, ..Default::default() };
        ir::after_event(desktop, event, &mut ir::RouterCommandBatch::default());
        seat
    }
}

impl Seat {
    pub fn new() -> Self {
        let mut batch = ir::RouterCommandBatch::default();
        ir::seat_new(&mut batch);
        assert!(!batch.failed, "active input delivery");
        Self { candidates: Vec::new() }
    }

    pub fn lock_leds(&self) -> u8 {
        ir::lock_leds()
    }
    pub fn enable_shell(&mut self) {
        ir::enable_shell();
    }
#[cfg(test)]
    pub fn active_surface(&self) -> Option<u64> {
        let view = ir::snapshot().surface_focus;
        (view != 0).then_some(view)
    }
#[cfg(test)]
    pub fn active_view(&self) -> Option<Option<WindowId>> {
        let s = ir::snapshot();
        s.shell_mode.then(|| window(s.view_focus))
    }

    pub fn replace_output_commands(
        &mut self,
        out: &mut VecDeque<Command>,
        resizes: impl IntoIterator<Item = Command>,
    ) {
        let mut batch = ir::RouterCommandBatch::default();
        ir::replace_output_commands(&mut batch);
        emit(out, &batch);
        out.extend(resizes);
    }

    pub fn suspend_output(&mut self, out: &mut VecDeque<Command>) {
        let mut batch = ir::RouterCommandBatch::default();
        ir::suspend_output(&mut batch);
        emit(out, &batch);
    }

    #[allow(dead_code)]
    pub fn output_changed(&mut self, out: &mut VecDeque<Command>) {
        let mut batch = ir::RouterCommandBatch::default();
        ir::output_changed(&mut batch);
        emit(out, &batch);
    }

    pub fn focus_view(&mut self, window: Option<WindowId>, primary: impl Into<Option<WindowId>>, out: &mut VecDeque<Command>) {
        let primary = primary.into();
        let mut batch = ir::RouterCommandBatch::default();
        ir::focus_view(id(window), id(primary), &mut batch);
        emit(out, &batch);
    }

    pub fn composition_focus(&mut self, window: Option<WindowId>, primary: impl Into<Option<WindowId>>, out: &mut VecDeque<Command>) {
        let primary = primary.into();
        let mut batch = ir::RouterCommandBatch::default();
        ir::composition_focus(id(window), id(primary), &mut batch);
        emit(out, &batch);
    }

    pub fn retain_surfaces(&mut self, live: &[u64], out: &mut VecDeque<Command>) {
        let s = ir::snapshot();
        let mut batch = ir::RouterCommandBatch::default();
        ir::retain_surfaces(
            live.contains(&s.surface_capture),
            live.contains(&s.surface_inside),
            live.contains(&s.surface_focus),
            &mut batch,
        );
        emit(out, &batch);
    }

    fn navigate(
        &mut self,
        desktop: &mut Desktop,
        registry: &mut Registry,
        primary: Option<WindowId>,
        e: ir::RouterEvent,
        out: &mut VecDeque<Command>,
    ) -> Result<Option<bool>, ()> {
        if e.tag != ir::KEY_EVENT || ir::navigation_bit(e.key, e.label) == 0 {
            return Ok(None);
        }
        let focused = desktop.focused();
        let group = focused.and_then(|w| desktop.window_group(w));
        let tabs = group.map_or(&[][..], |g| g.tabs());
        let output = desktop.output_layout().for_rect(shell::active_output(desktop));
        let mut ctx = ir::RouterContext {
            focused: id(focused),
            popup: desktop.active_popup().unwrap_or_default(),
            workspace: desktop.active_workspace(output).into(),
            group: group.is_some(),
            count: tabs.len(),
            index: tabs.iter().position(|&w| Some(w) == focused).unwrap_or(tabs.len()),
            directional: true,
        };
        let a = ir::navigation(e, ctx);
        let result = match a.action {
            0 => return Ok(None),
            ir::NAV_CONSUMED => Ok(()),
            ir::SHOW_DESKTOP => desktop.toggle_show_desktop(output),
            ir::HISTORY => {
                desktop.request_clipboard_history();
                Ok(())
            }
            ir::LAUNCHER => {
                desktop.request_launcher();
                Ok(())
            }
            ir::WORKSPACE if a.moving => desktop.move_focused_to_workspace(output, a.workspace as u8),
            ir::WORKSPACE => desktop.switch_workspace(output, a.workspace as u8),
            ir::GROUP_TAB => desktop.select_group_tab(tabs[a.tab]),
            ir::DIRECTION => {
                let axis = if a.vertical { Axis::Y } else { Axis::X };
                if let Some(app) = registry.directional_window(desktop, axis, a.forward) {
                    registry.focus(desktop, app)
                } else {
                    // Resolve a missing neighbor before committing the shortcut.
                    ctx.directional = false;
                    ir::navigation(e, ctx);
                    Ok(())
                }
            }
            _ => unreachable!("unknown navigation action"),
        };
        let mut batch = ir::RouterCommandBatch::default();
        ir::navigation_complete(result.is_ok(), id(desktop.focused()), id(primary), &mut batch);
        emit(out, &batch);
        if batch.failed { Err(()) } else { Ok(Some(batch.changed)) }
    }

    fn ring(&mut self, desktop: &Desktop, registry: &Registry, event: Option<ir::RouterEvent>) -> ir::RouterRing {
        let state = ir::snapshot().switching;
        let current = desktop.focused();
        let mut ring = ir::RouterRing {
            current_live: current.and_then(|w| desktop.input_bounds(w)).is_some(),
            ..Default::default()
        };
        if !state.cycling && !state.reset_pending {
            if !event.is_some_and(|e| e.tag == ir::KEY_EVENT && e.key == ir::TAB && e.state != ir::RELEASE) {
                return ring;
            }
            self.candidates.clear();
            let ordered = || registry.ordered_live(desktop).rev();
            if self.candidates.try_reserve_exact(ordered().count()).is_err() {
                return ring;
            }
            self.candidates.extend(ordered().map(|(app, _, w, _, _)| (app, w)));
        }
        ring.admitted = true;
        for &(app, w) in &self.candidates {
            let live = registry.live().find(|&(a, _, _, _, _)| a == app);
            ir::candidate(
                &mut ring,
                state,
                id(current),
                w.raw(),
                live.is_some_and(|(_, _, window, _, _)| window == w),
                live.is_some_and(|(_, _, _, _, closing)| closing),
                live.is_some_and(|(_, _, _, role, _)| role == WindowRole::Shell),
                desktop.input_bounds(w).is_some(),
            );
        }
        ring
    }

    fn switch(
        &mut self,
        desktop: &mut Desktop,
        registry: &mut Registry,
        primary: Option<WindowId>,
        event: Option<ir::RouterEvent>,
        out: &mut VecDeque<Command>,
    ) -> Result<(bool, bool), ()> {
        let ring = self.ring(desktop, registry, event);
        let before = id(desktop.focused());
        let action = ir::switch_event(event.unwrap_or_default(), ring, before, event.is_none());
        let result = match action.action {
            ir::RAISE => registry.focus(desktop, self.candidates[action.index - 1].0).map(|_| true),
            ir::RESTORE | ir::RESTORE_EXTERNAL => {
                let target = if action.action == ir::RESTORE_EXTERNAL {
                    window(action.target)
                } else {
                    action.index.checked_sub(1).map(|i| self.candidates[i].1)
                };
                let result = desktop.restore_switch_order(self.candidates.iter().map(|&(_, w)| w), target);
                self.candidates.clear();
                result
            }
            0 => Ok(false),
            _ => unreachable!("unknown switch action"),
        };
        let mut batch = ir::RouterCommandBatch::default();
        ir::switch_outcome(before, id(desktop.focused()), result.is_ok(), result.unwrap_or(false), &mut batch);
        emit(out, &batch);
        let outcome = (batch.changed, batch.consumed);
        let reset_ok = !batch.reset_pointer || desktop.reset_pointer().is_ok();
        ir::switch_complete(id(primary), reset_ok, &mut batch);
        emit(out, &batch);
        if batch.failed { Err(()) } else { Ok(outcome) }
    }

    pub fn batch_registered(
        &mut self,
        desktop: &mut Desktop,
        registry: &mut Registry,
        primary: impl Into<Option<WindowId>>,
        events: &[Event],
        out: &mut VecDeque<Command>,
    ) -> Result<bool, ()> {
        let primary = primary.into();
        let admission = ir::admission(true, scan(events).lost, events.len());
        if admission.failed {
            return Err(());
        }
        if admission.skip {
            return Ok(false);
        }
        if !admission.registered {
            self.batch(desktop, primary, events, out)?;
            return Ok(false);
        }
        out.try_reserve(admission.reserve).map_err(|_| ())?;
        let (mut changed, _) = self.switch(desktop, registry, primary, None, out)?;
        let mut start = 0;
        for index in 0..=events.len() {
            let e = events.get(index).copied().map(encode_event).unwrap_or_default();
            let step = ir::batch_step(start, index, events.len(), e.tag, true);
            if step.failed {
                return Err(());
            }
            if step.first < step.end {
                self.batch(desktop, primary, &events[step.first..step.end], out)?;
            }
            if !step.process {
                continue;
            }
            let consumed = if let Some(damage) = self.navigate(desktop, registry, primary, e, out)? {
                changed |= damage;
                true
            } else {
                let (damage, consumed) = self.switch(desktop, registry, primary, Some(e), out)?;
                changed |= damage;
                if e.tag == ir::RESYNC {
                    let mut batch = ir::RouterCommandBatch::default();
                    ir::resynchronize(&mut batch);
                    emit(out, &batch);
                    desktop.batch(&events[index..=index]);
                    changed |= batch.changed | self.switch(desktop, registry, primary, None, out)?.0;
                    batch.consumed
                } else {
                    consumed
                }
            };
            start = ir::batch_advance(step, true, consumed);
        }
        Ok(changed)
    }

    pub fn batch(
        &mut self,
        desktop: &mut Desktop,
        window: impl Into<Option<WindowId>>,
        events: &[Event],
        out: &mut VecDeque<Command>,
    ) -> Result<(), ()> {
        let window = window.into();
        let admission = ir::admission(false, scan(events).lost, events.len());
        if admission.failed {
            return Err(());
        }
        if admission.skip {
            return Ok(());
        }
        out.try_reserve(admission.reserve).map_err(|_| ())?;
        let mut batch = ir::RouterCommandBatch::default();
        ir::reconcile_popup(context(desktop, window, Default::default()), &mut batch);
        emit(out, &batch);
        let mut start = 0;
        for index in 0..=events.len() {
            let e = events.get(index).copied().map(encode_event).unwrap_or_default();
            let step = ir::batch_step(start, index, events.len(), e.tag, false);
            if step.failed {
                return Err(());
            }
            if step.first < step.end {
                let motion = &events[step.first..step.end];
                let before = bounds(desktop, window);
                desktop.batch(motion);
                let m = encode_event(motion[0]);
                let mut d = pointer_context(desktop, window, m);
                d.before = before;
                ir::after_event(d, m, &mut batch);
                emit(out, &batch);
            }
            if !step.process {
                continue;
            }
            start = ir::batch_advance(step, false, false);
            let mut d = context(desktop, window, e);
            let action = ir::before_event(d, e);
            let mut cancelled = false;
            match action {
                ir::DISMISS => desktop.dismiss_popups().map_err(|_| ())?,
                ir::CANCEL_GESTURE => cancelled = desktop.cancel_gesture().map_err(|_| ())?,
                ir::SNAP => desktop.snap_drag_at_release().map_err(|_| ())?,
                _ => {}
            }
            if action != 0 {
                d = context(desktop, window, e);
            }
            ir::consume(d, e, action, cancelled, &mut batch);
            emit(out, &batch);
            if batch.consumed {
                continue;
            }
            desktop.batch(&events[index..=index]);
            if e.tag == ir::KEY_EVENT {
                d.focused = id(desktop.focused());
            } else {
                d = pointer_context(desktop, window, e);
            }
            ir::after_event(d, e, &mut batch);
            emit(out, &batch);
            if batch.failed {
                return Err(());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    Completed,
    Rejected(u32),
    Busy,
}

#[derive(Default)]
pub struct Delivery {
    ticket: u64,
    index: u32,
}

impl Delivery {
    pub fn reserve(&mut self, has_work: bool) -> bool {
        let ticket = ir::reserve(has_work);
        if ticket == 0 {
            return false;
        }
        self.ticket = ticket;
        self.index = 0;
        true
    }

    pub fn observe(&mut self, result: Dispatch) -> bool {
        let dispatch = match result {
            Dispatch::Completed => ir::COMPLETED,
            Dispatch::Rejected(_) => ir::REJECTED,
            Dispatch::Busy => ir::BUSY,
        };
        let observed = ir::observe(self.ticket, self.index, dispatch);
        if observed {
            self.index += 1;
        }
        observed
    }

    pub fn retry_delay_ms(&self) -> u64 {
        ir::retry_delay_ms()
    }
    pub fn retire(&mut self) -> bool {
        ir::retire(core::mem::take(&mut self.ticket))
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        if self.ticket != 0 {
            self.retire();
        }
    }
}

fn dispatch_result(r: ir::RouterDeliveryResult) -> Result<Dispatch, u32> {
    match r.dispatch {
        ir::COMPLETED => Ok(Dispatch::Completed),
        ir::REJECTED => Ok(Dispatch::Rejected(r.status)),
        ir::BUSY => Ok(Dispatch::Busy),
        _ => Err(r.status),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn disposition(status: u32) -> Result<Dispatch, u32> {
    dispatch_result(ir::disposition(status))
}
#[cfg(test)]
pub fn view_disposition(command: Command, status: u32) -> Result<Dispatch, u32> {
    dispatch_result(ir::view_disposition(command.tag(), status))
}

/// Drain at most eight synchronous frontend calls. Each closure must end its
/// own borrow/mask before returning; BUSY and errors retain the current command.
/// The caller refreshes the authoritative frontend snapshot once after draining.
pub fn drain_commands(
    mut next: impl FnMut() -> Option<Command>,
    mut dispatch: impl FnMut(Command) -> Result<Dispatch, u32>,
    mut retire: impl FnMut(Dispatch),
) -> Result<(), u32> {
    for _ in 0..8 {
        let Some(command) = next() else {
            break;
        };
        match dispatch(command)? {
            Dispatch::Busy => break,
            result => retire(result),
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct Batches(pub Vec<Vec<Event>>, bool, Option<u64>);
impl Batches {
    pub fn oldest_observation(&self) -> Option<u64> {
        self.2
    }
    fn state(&self) -> ir::RouterBatches {
        ir::RouterBatches { motion: self.1, observed: self.2.is_some(), oldest: self.2.unwrap_or_default() }
    }
    pub fn device_boundary(&mut self) {
        let mut state = self.state();
        ir::device_boundary(&mut state);
        self.1 = state.motion;
    }
    fn push(&mut self, events: &[Event], ns: Option<u64>) {
        let mut state = self.state();
        if ir::batch(&mut state, scan(events), ns.is_some(), ns.unwrap_or_default()) {
            self.0.last_mut().expect("pending motion").extend_from_slice(events);
        } else {
            self.0.push(events.to_vec());
        }
        self.1 = state.motion;
        self.2 = state.observed.then_some(state.oldest);
    }
}
impl InputSink for Batches {
    fn batch_at(&mut self, events: &[Event], ns: u64) {
        self.push(events, Some(ns));
    }
    fn batch(&mut self, events: &[Event]) {
        self.push(events, None);
    }
}

#[cfg(test)]
mod switch_admission_tests {
    use super::*;
    #[test]
    fn motion_batches_merge_only_between_transition_and_device_boundaries() {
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
        let tab = encode_event(Event::Key { key: Key::Tab, state: KeyState::Pressed });
        let action = ir::switch_event(tab, ir::RouterRing::default(), w.raw(), false);
        assert!(action.refused && action.consumed);
        let mut batch = ir::RouterCommandBatch::default();
        ir::switch_outcome(w.raw(), w.raw(), false, false, &mut batch);
        assert!(!batch.changed && !batch.reset_pointer);
        emit(&mut out, &batch);
        ir::switch_complete(w.raw(), true, &mut batch);
        emit(&mut out, &batch);
        assert_eq!(out,before);assert_eq!(ir::snapshot().held,16);assert_eq!(seat.active_view(),Some(Some(w)));
        seat.batch_registered(&mut desktop,&mut registry,w,&[Event::Key{key:Key::LeftAlt,state:KeyState::Released}],&mut out).unwrap();
        assert_eq!(out.pop_back(),Some(Command::ViewKey{window:Some(w),key:Key::LeftAlt,state:KeyState::Released,modifiers:0}));
    }
}

#[cfg(test)]
mod pointer_admission_tests {
    use super::*;
    use aluminos_input::Axis;
    use aluminos_scene::{Color,Rect};
    fn pointer(desktop:&Desktop, primary:WindowId, pressed:bool, out:&mut VecDeque<Command>) {
        let e = encode_event(Event::Button { button: Button::Primary, pressed });
        let mut batch = ir::RouterCommandBatch::default();
        ir::pointer(pointer_context(desktop, Some(primary), e), e, &mut batch);
        emit(out, &batch);
    }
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
        pointer(&desktop,lower,true,&mut out);
        pointer(&desktop,lower,false,&mut out);
        assert!(out.is_empty());assert_eq!(seat.active_view(),Some(Some(upper)));
        assert_eq!(ir::snapshot().buttons,0);assert!(!ir::snapshot().view_capture);
        desktop.focus_window(lower).unwrap();
        pointer(&desktop,lower,true,&mut out);
        pointer(&desktop,lower,false,&mut out);
        let edges:Vec<_>=out.iter().filter_map(|c|match c {Command::ViewPointer{window,kind,buttons,..}if *kind<2=>Some((*window,*kind,*buttons)),_=>None}).collect();
        assert_eq!(edges,[(Some(lower),0,1),(Some(lower),1,0)]);
        assert_eq!(seat.active_view(),Some(Some(lower)));
    }
    #[test]
    fn declined_primary_raise_does_not_deliver_legacy_button_pair() {
        let (desktop,lower,_)=setup();let _seat=Seat::new();let mut out=VecDeque::new();
        pointer(&desktop,lower,true,&mut out);
        pointer(&desktop,lower,false,&mut out);
        assert!(out.is_empty());assert_eq!(ir::snapshot().buttons,0);
    }
    #[test]
    fn already_delivered_capture_keeps_release_when_focus_changes() {
        let (mut desktop,lower,upper)=setup();let mut seat=Seat::new();seat.enable_shell();let mut out=VecDeque::new();
        desktop.focus_window(lower).unwrap();seat.focus_view(Some(lower),lower,&mut out);out.clear();
        pointer(&desktop,lower,true,&mut out);
        desktop.focus_window(upper).unwrap();seat.focus_view(Some(upper),lower,&mut out);
        pointer(&desktop,lower,false,&mut out);
        let edges:Vec<_>=out.iter().filter_map(|c|match c {Command::ViewPointer{window,kind,buttons,..}if *kind<2=>Some((*window,*kind,*buttons)),_=>None}).collect();
        assert_eq!(edges,[(Some(lower),0,1),(Some(lower),1,0)]);assert_eq!(ir::snapshot().buttons,0);
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;
    #[test]
    fn lock_leds_toggle_on_presses_only_and_keep_independent_bits() {
        let s=Seat::new();assert_eq!(s.lock_leds(),0);
        for (key,mask) in [(Key::NumLock,1),(Key::CapsLock,3),(Key::ScrollLock,7)] {
            ir::key(encode_key(key).0,encode_state(KeyState::Pressed));assert_eq!(s.lock_leds(),mask);
            ir::key(encode_key(key).0,encode_state(KeyState::Repeat));ir::key(encode_key(key).0,encode_state(KeyState::Released));assert_eq!(s.lock_leds(),mask);
        }
        ir::key(encode_key(Key::CapsLock).0,encode_state(KeyState::Pressed));assert_eq!(s.lock_leds(),5);
        ir::key(encode_key(Key::NumLock).0,encode_state(KeyState::Pressed));ir::key(encode_key(Key::ScrollLock).0,encode_state(KeyState::Pressed));assert_eq!(s.lock_leds(),0);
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
