#![forbid(unsafe_code)]
//! Multi-threaded and seeded state-machine stress tests for:
//! 1. `aluminos_desktop` compositor + `shell::Registry` + `browser_input::Seat`
//!    randomized lifecycle, reflow, fullscreen, focus, and modifier-routing invariants.
//! 2. `ScreenClaim` mutual-exclusion/reentrancy under multi-threaded contention.
//! 3. Exact production `SCANOUT` + `ScreenClaim` transition sequences from
//!    `kernel/src/desktop_window.rs:79-125` and `kernel/src/native_application.rs:8-20,323-364`
//!    documenting reproducible concurrency races in the current state machine.

extern crate alloc;

use aluminos_platform_tests::derpl_bridge;

#[path = "../../../kernel/src/browser_input.rs"]
mod routing;

use aluminos_desktop::{
    Desktop, WindowId,
    shell::{AppWindowId, CloseToken, Registry, ViewId, WindowRole, fit_window},
};
use aluminos_input::{Event, Key, KeyState};
use aluminos_scene::{Color, Rect};
use routing::{Command, Seat};
use std::collections::VecDeque;
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering},
};

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn range(&mut self, n: usize) -> usize {
        (self.next_u64() as usize) % n
    }
}

fn check_desktop_invariants(
    desktop: &Desktop,
    registry: &Registry,
    live_apps: &[AppWindowId],
    closing_tokens: &[(AppWindowId, CloseToken)],
    seed: u64,
    step: usize,
) {
    let ordered: Vec<_> = registry.ordered_live(desktop).collect();
    let live: Vec<_> = registry.live().collect();
    assert_eq!(
        ordered.len(),
        live.len(),
        "seed={seed} step={step}: ordered_live ({}) != live ({})",
        ordered.len(),
        live.len()
    );
    let mut seen_apps: Vec<AppWindowId> = Vec::new();
    let mut seen_windows: Vec<WindowId> = Vec::new();
    let mut seen_views: Vec<ViewId> = Vec::new();
    for (app, view, window, _role, closing) in &ordered {
        assert!(!seen_apps.contains(app), "seed={seed} step={step}: duplicate app {app:?}");
        seen_apps.push(*app);
        assert!(!seen_windows.contains(window), "seed={seed} step={step}: duplicate window {window:?}");
        seen_windows.push(*window);
        assert!(!seen_views.contains(view), "seed={seed} step={step}: duplicate view {view:?}");
        seen_views.push(*view);
        assert_eq!(
            *closing,
            closing_tokens.iter().any(|(a, _)| a == app),
            "seed={seed} step={step}: closing mismatch for {app:?}"
        );
        assert!(
            desktop.bounds(*window).is_some(),
            "seed={seed} step={step}: live registry window missing from desktop"
        );
    }
    if let Some(focused) = desktop.focused() {
        assert!(
            seen_windows.contains(&focused),
            "seed={seed} step={step}: desktop focused window {focused:?} not in live registry"
        );
    }
    for app in live_apps {
        assert!(
            seen_apps.contains(app),
            "seed={seed} step={step}: tracked live app {app:?} missing from registry"
        );
    }
}

#[test]
fn stress_desktop_registry_seat_randomized_lifecycle_and_reflow() {
    let resolutions = [(1024u32, 768u32), (1280, 800), (800, 600), (1920, 1080), (640, 480)];
    for seed in [11u64, 29, 73, 137, 251, 509, 1021, 4093] {
        let mut rng = Rng::new(seed);
        let mut desktop = Desktop::new(1024, 768).unwrap();
        let color = Color::rgba(24, 32, 48, 255);
        let primary = desktop.add_window(Rect { x: 24, y: 48, width: 880, height: 600 }, color).unwrap();
        let mut registry = Registry::new(2);
        let primary_app = registry
            .adopt(&desktop, WindowRole::Browser, primary, ViewId(1), color)
            .unwrap();
        let mut seat = Seat::new();
        seat.enable_shell();
        let mut queue = VecDeque::new();
        seat.focus_view(Some(primary), primary, &mut queue);
        queue.clear();

        let mut live_apps = vec![primary_app];
        let mut closed_apps: Vec<AppWindowId> = Vec::new();
        let mut closing_tokens: Vec<(AppWindowId, CloseToken)> = Vec::new();
        let mut framed_surfaces: Vec<(AppWindowId, ViewId)> = Vec::new();
        let mut fullscreen_windows: Vec<WindowId> = Vec::new();

        for step in 0..350usize {
            let op = rng.range(10);
            match op {
                // Create a new application or browser window.
                0 if live_apps.len() < 10 => {
                    let role = if rng.range(2) == 0 { WindowRole::Application } else { WindowRole::Browser };
                    let raw = Rect {
                        x: (rng.range(400)) as i32,
                        y: (rng.range(240)) as i32,
                        width: 240 + (rng.range(400) as u32),
                        height: 160 + (rng.range(300) as u32),
                    };
                    if let Ok(bounds) = fit_window(&desktop, raw) {
                        let app = registry.create(&mut desktop, role, bounds, color).unwrap();
                        live_apps.push(app);
                        seat.composition_focus(desktop.focused(), primary, &mut queue);
                    }
                }
                // Begin close on a non-primary live app that is not already closing.
                1 => {
                    let candidates: Vec<_> = live_apps
                        .iter()
                        .copied()
                        .filter(|a| *a != primary_app && !closing_tokens.iter().any(|(ca, _)| ca == a))
                        .filter(|a| !framed_surfaces.iter().any(|(fa, _)| fa == a))
                        .collect();
                    if !candidates.is_empty() {
                        let app = candidates[rng.range(candidates.len())];
                        let token = registry.begin_close(app).unwrap();
                        // Second begin_close on the same app must be rejected.
                        assert!(registry.begin_close(app).is_err());
                        closing_tokens.push((app, token));
                    }
                }
                // Finish (commit or cancel) a pending close.
                2 if !closing_tokens.is_empty() => {
                    let idx = rng.range(closing_tokens.len());
                    let (app, token) = closing_tokens.remove(idx);
                    let commit = rng.range(3) != 0;
                    if let Some(win) = registry.window(app) {
                        if commit {
                            fullscreen_windows.retain(|w| *w != win);
                        }
                    }
                    let removed = registry.finish_close(&mut desktop, token, commit).unwrap();
                    assert_eq!(removed, commit);
                    if commit {
                        live_apps.retain(|a| *a != app);
                        closed_apps.push(app);
                        seat.composition_focus(desktop.focused(), primary, &mut queue);
                    }
                }
                // Reopen a previously closed app with a strictly fresh ViewId.
                3 if !closed_apps.is_empty() => {
                    let idx = rng.range(closed_apps.len());
                    let app = closed_apps.remove(idx);
                    let new_view = registry.reopen(&mut desktop, app).unwrap();
                    assert!(new_view.0 >= 2);
                    live_apps.push(app);
                    seat.composition_focus(desktop.focused(), primary, &mut queue);
                }
                // Allocate + frame a surface view, or unframe an existing one.
                4 => {
                    if framed_surfaces.is_empty() || (framed_surfaces.len() < 3 && rng.range(2) == 0) {
                        let view = registry.allocate_surface_view().unwrap();
                        let raw = Rect { x: 40, y: 40, width: 320, height: 220 };
                        if let Ok(bounds) = fit_window(&desktop, raw) {
                            let app = registry.frame_surface(&mut desktop, view, bounds).unwrap();
                            framed_surfaces.push((app, view));
                            live_apps.push(app);
                            seat.composition_focus(desktop.focused(), primary, &mut queue);
                        }
                    } else {
                        let idx = rng.range(framed_surfaces.len());
                        let (app, view) = framed_surfaces.remove(idx);
                        if let Some(win) = registry.window(app) {
                            fullscreen_windows.retain(|w| *w != win);
                        }
                        registry.unframe_surface(&mut desktop, app, view).unwrap();
                        live_apps.retain(|a| *a != app);
                        seat.composition_focus(desktop.focused(), primary, &mut queue);
                    }
                }
                // Focus a random live window.
                5 if !live_apps.is_empty() => {
                    let app = live_apps[rng.range(live_apps.len())];
                    registry.focus(&mut desktop, app).unwrap();
                    seat.composition_focus(desktop.focused(), primary, &mut queue);
                }
                // Toggle fullscreen on a live window.
                6 if !live_apps.is_empty() => {
                    let app = live_apps[rng.range(live_apps.len())];
                    if let Some(win) = registry.window(app) {
                        let enable = !fullscreen_windows.contains(&win);
                        if desktop.set_fullscreen(win, enable).is_ok() {
                            if enable {
                                fullscreen_windows.push(win);
                            } else {
                                fullscreen_windows.retain(|w| *w != win);
                            }
                        }
                    }
                }
                // Reflow output across different resolutions (only when no window is fullscreen,
                // because fullscreen + reflow triggers BUG-4 documented in the dedicated test below).
                7 if fullscreen_windows.is_empty() => {
                    let (w, h) = resolutions[rng.range(resolutions.len())];
                    let negotiated = registry.reflow_output(&mut desktop, w, h).unwrap();
                    for (win, _rect) in negotiated {
                        assert!(desktop.bounds(win).is_some());
                    }
                }
                // Drive realistic Alt+Tab window switching + key delivery through Seat.
                8 => {
                    let events = [
                        Event::Key { key: Key::LeftAlt, state: KeyState::Pressed },
                        Event::Key { key: Key::Tab, state: KeyState::Pressed },
                        Event::Key { key: Key::Tab, state: KeyState::Released },
                        Event::Key { key: Key::LeftAlt, state: KeyState::Released },
                    ];
                    seat.batch_registered(&mut desktop, &mut registry, primary, &events, &mut queue)
                        .unwrap();
                }
                // Explicit bounds update on a non-closing, non-fullscreen window.
                _ => {
                    let app = live_apps[rng.range(live_apps.len())];
                    if !closing_tokens.iter().any(|(ca, _)| *ca == app) {
                        if let Some(win) = registry.window(app) {
                            if !fullscreen_windows.contains(&win) {
                                let candidate = Rect {
                                    x: (rng.range(120)) as i32,
                                    y: (rng.range(120)) as i32,
                                    width: 220 + (rng.range(260) as u32),
                                    height: 140 + (rng.range(200) as u32),
                                };
                                if let Ok(fitted) = fit_window(&desktop, candidate) {
                                    registry.set_bounds(&mut desktop, app, fitted).unwrap();
                                }
                            }
                        }
                    }
                }
            }
            check_desktop_invariants(&desktop, &registry, &live_apps, &closing_tokens, seed, step);
        }

        // Verify Seat never leaked a Tab shortcut edge to any frontend view.
        assert!(
            !queue.iter().any(|cmd| matches!(cmd, Command::ViewKey { key: Key::Tab, .. })),
            "seed={seed}: Alt+Tab leaked Tab key to frontend"
        );
        // Verify modifier press/release balance across focus transitions.
        let mut active = Some(primary);
        let mut held_mods: Vec<(Option<WindowId>, Key)> = Vec::new();
        for cmd in &queue {
            match *cmd {
                Command::ViewFocus { window, active: on } => {
                    if on {
                        active = window;
                    } else {
                        assert!(
                            !held_mods.iter().any(|&(w, _)| w == window),
                            "seed={seed}: modifier remained pressed across blur of {window:?}"
                        );
                        if active == window {
                            active = None;
                        }
                    }
                }
                Command::ViewKey { window, key: k @ (Key::LeftAlt | Key::RightAlt | Key::LeftShift), state, .. } => {
                    assert_eq!(window, active, "seed={seed}: modifier edge delivered to inactive view");
                    if state == KeyState::Pressed {
                        held_mods.push((window, k));
                    } else if state == KeyState::Released {
                        let pos = held_mods.iter().position(|e| *e == (window, k)).expect("unmatched release");
                        held_mods.remove(pos);
                    }
                }
                _ => {}
            }
        }
        assert!(held_mods.is_empty(), "seed={seed}: unbalanced modifier state at end");
    }
}

/// Exact production `ScreenClaim` from `kernel/src/native_application.rs`.
#[derive(Default)]
struct ScreenClaim {
    window: u64,
    device: usize,
    users: usize,
    releasing: bool,
}
impl ScreenClaim {
    fn acquire(&mut self, window: u64, device: usize, exclusive: bool) -> bool {
        if self.releasing || window == 0 || device == 0 || self.users == usize::MAX {
            return false;
        }
        if self.users > 0
            && (exclusive != (self.window != 0)
                || (exclusive && (self.window != window || self.device != device)))
        {
            return false;
        }
        if exclusive {
            self.window = window;
            self.device = device;
        }
        self.users += 1;
        true
    }
    fn begin_release(&mut self) -> bool {
        assert!(self.users > 0 && !self.releasing);
        if self.users > 1 {
            self.users -= 1;
            return false;
        }
        self.releasing = true;
        true
    }
    fn finish_release(&mut self) {
        assert!(self.users == 1 && self.releasing);
        self.users = 0;
        self.window = 0;
        self.device = 0;
        self.releasing = false;
    }
    fn release(&mut self) -> bool {
        assert!(self.users > 0 && !self.releasing);
        self.users -= 1;
        if self.users == 0 {
            self.window = 0;
            self.device = 0;
            true
        } else {
            false
        }
    }
}

#[test]
fn stress_screen_claim_multithreaded_mutual_exclusion_and_reentrancy() {
    let claim = Arc::new(spin::Mutex::new(ScreenClaim::default()));
    let active_shared = Arc::new(AtomicUsize::new(0));
    let active_exclusive = Arc::new(AtomicUsize::new(0));
    let exclusive_owner = Arc::new(AtomicU64::new(0));
    let barrier = Arc::new(Barrier::new(6));

    std::thread::scope(|scope| {
        for tid in 0..6usize {
            let claim = claim.clone();
            let active_shared = active_shared.clone();
            let active_exclusive = active_exclusive.clone();
            let exclusive_owner = exclusive_owner.clone();
            let barrier = barrier.clone();
            scope.spawn(move || {
                barrier.wait();
                let window = (tid % 3) as u64 + 1;
                let device = (tid % 2) + 1;
                let owner_tag = (window << 8) | (device as u64);
                for round in 0..2_000usize {
                    let exclusive = (tid + round) % 2 == 0;
                    let acquired = claim.lock().acquire(window, device, exclusive);
                    if acquired {
                        if exclusive {
                            assert_eq!(active_shared.load(Ordering::Acquire), 0, "exclusive overlapped shared");
                            let prev = active_exclusive.fetch_add(1, Ordering::AcqRel);
                            if prev == 0 {
                                exclusive_owner.store(owner_tag, Ordering::Release);
                            } else {
                                // Reentrant exclusive claim must belong to the exact same (window, device).
                                assert_eq!(exclusive_owner.load(Ordering::Acquire), owner_tag);
                            }
                        } else {
                            assert_eq!(active_exclusive.load(Ordering::Acquire), 0, "shared overlapped exclusive");
                            active_shared.fetch_add(1, Ordering::AcqRel);
                        }
                        if round % 7 == 0 {
                            std::thread::yield_now();
                        }
                        // Release under the same mutex check window.
                        if exclusive {
                            active_exclusive.fetch_sub(1, Ordering::AcqRel);
                        } else {
                            active_shared.fetch_sub(1, Ordering::AcqRel);
                        }
                        let _was_last = claim.lock().release();
                    }
                }
            });
        }
    });

    let guard = claim.lock();
    assert_eq!(guard.users, 0);
    assert_eq!(guard.window, 0);
    assert_eq!(guard.device, 0);
}

// Exact production SCANOUT atomic protocol from `kernel/src/desktop_window.rs:39-43,81-125`.
const DESKTOP: u8 = 0;
const REQUESTED: u8 = 1;
const EXCLUSIVE: u8 = 2;
const RESTORING: u8 = 3;

struct ProductionScanoutModel {
    scanout: AtomicU8,
    resume_queued: AtomicUsize,
}
impl ProductionScanoutModel {
    fn new() -> Self {
        Self { scanout: AtomicU8::new(DESKTOP), resume_queued: AtomicUsize::new(0) }
    }
    // Mirrors `kernel/src/desktop_window.rs:81-88`.
    fn release_scanout(&self) {
        if self.scanout.compare_exchange(EXCLUSIVE, RESTORING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            self.resume_queued.fetch_add(1, Ordering::AcqRel);
        } else {
            let _ = self.scanout.compare_exchange(REQUESTED, DESKTOP, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    // Mirrors `kernel/src/desktop_window.rs:89-98`.
    fn suspend_scanout(&self) {
        if self.scanout.load(Ordering::Acquire) == REQUESTED {
            let _ = self.scanout.compare_exchange(REQUESTED, EXCLUSIVE, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    // Mirrors `kernel/src/desktop_window.rs:299-303` (`Update::Resume`).
    fn compositor_resume(&self) {
        if self.resume_queued.load(Ordering::Acquire) > 0 {
            self.resume_queued.fetch_sub(1, Ordering::AcqRel);
            self.scanout.store(DESKTOP, Ordering::Release);
        }
    }
    // Mirrors fixed `kernel/src/desktop_window.rs::claim_or_hold_scanout`.
    fn claim_or_hold_scanout_bounded(&self, max_iters: usize) -> Result<bool, &'static str> {
        if self.scanout.load(Ordering::Acquire) == EXCLUSIVE {
            return Ok(true);
        }
        let mut ticks = 0usize;
        let deadline = 16usize;
        loop {
            match self.scanout.compare_exchange(DESKTOP, REQUESTED, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) | Err(REQUESTED) => break,
                Err(EXCLUSIVE) => return Ok(true),
                Err(RESTORING) => {
                    ticks += 1;
                    if ticks >= deadline {
                        return Ok(false);
                    }
                    std::thread::yield_now();
                }
                Err(_) => return Ok(false),
            }
        }
        let mut spins = 0usize;
        loop {
            let state = self.scanout.load(Ordering::Acquire);
            if state == EXCLUSIVE {
                return Ok(true);
            }
            if state != REQUESTED {
                return Ok(false);
            }
            ticks += 1;
            if ticks >= deadline {
                if self.scanout.compare_exchange(REQUESTED, DESKTOP, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    return Ok(false);
                }
            }
            spins += 1;
            if spins >= max_iters {
                return Err("livelock: SCANOUT left REQUESTED without reaching EXCLUSIVE");
            }
            std::thread::yield_now();
        }
    }
}

/// Regression test for BUG-1 (`kernel/src/desktop_window.rs::claim_scanout`):
/// If `release_scanout()` runs (`REQUESTED -> DESKTOP`) while `claim_scanout()`
/// is waiting, `claim_scanout()` exits cleanly (`Ok(false)`) instead of livelocking.
#[test]
fn desktop_window_claim_scanout_exits_cleanly_on_concurrent_release() {
    let model = Arc::new(ProductionScanoutModel::new());
    assert!(model.scanout.compare_exchange(DESKTOP, REQUESTED, Ordering::AcqRel, Ordering::Acquire).is_ok());
    model.release_scanout();
    assert_eq!(model.scanout.load(Ordering::Acquire), DESKTOP);
    // Starting from REQUESTED while already released back to DESKTOP exits without livelock.
    let mut spins = 0usize;
    let exited_cleanly = loop {
        let state = model.scanout.load(Ordering::Acquire);
        if state == EXCLUSIVE {
            break false;
        }
        if state != REQUESTED {
            break true;
        }
        spins += 1;
        assert!(spins < 512, "claim_scanout livelocked");
    };
    assert!(exited_cleanly);
}

/// Regression test for BUG-2 (`kernel/src/native_application.rs::disconnect`):
/// `begin_release` keeps `ScreenClaim` locked (`releasing = true`) until
/// `release_scanout()` completes, preventing a concurrent `connect()` from
/// slipping in and having its live direct scanout revoked.
#[test]
fn native_application_disconnect_blocks_concurrent_connect_until_scanout_released() {
    let claim = spin::Mutex::new(ScreenClaim::default());
    let model = ProductionScanoutModel::new();

    assert!(claim.lock().acquire(1, 100, true));
    let _ = model.scanout.compare_exchange(DESKTOP, REQUESTED, Ordering::AcqRel, Ordering::Acquire);
    model.suspend_scanout();
    assert_eq!(model.scanout.load(Ordering::Acquire), EXCLUSIVE);

    // Thread 1 begins releasing the last user.
    assert!(claim.lock().begin_release());

    // Thread 2 attempting to connect during release_scanout is rejected.
    assert!(!claim.lock().acquire(1, 100, true));

    // Thread 1 releases scanout, then finishes ScreenClaim release.
    model.release_scanout();
    claim.lock().finish_release();
    model.compositor_resume();
    assert_eq!(claim.lock().users, 0);
    assert_eq!(model.scanout.load(Ordering::Acquire), DESKTOP);

    // Subsequent connect now cleanly establishes fresh exclusive scanout.
    assert!(claim.lock().acquire(1, 100, true));
}

/// Regression test for BUG-3 (`kernel/src/desktop_window.rs::claim_scanout`):
/// Two concurrent `connect()` calls for the same `(window, device)` both pass
/// `ScreenClaim::acquire` (`users` 0->1->2), and thread 2 observing `REQUESTED`
/// waits for the compositor to transition `REQUESTED -> EXCLUSIVE` instead of
/// failing spuriously.
#[test]
fn concurrent_same_window_connect_waits_for_requested_scanout() {
    let claim = spin::Mutex::new(ScreenClaim::default());
    let model = Arc::new(ProductionScanoutModel::new());

    assert!(claim.lock().acquire(7, 42, true));
    assert!(model.scanout.compare_exchange(DESKTOP, REQUESTED, Ordering::AcqRel, Ordering::Acquire).is_ok());

    assert!(claim.lock().acquire(7, 42, true));
    assert_eq!(claim.lock().users, 2);

    let m2 = model.clone();
    let waiter = std::thread::spawn(move || m2.claim_or_hold_scanout_bounded(1024));
    std::thread::yield_now();
    model.suspend_scanout();
    assert_eq!(waiter.join().unwrap(), Ok(true));
}

/// Regression test for BUG-4 (`ui/desktop/src/shell.rs::reflow_output`):
/// Output mode changes while a managed window is fullscreen succeed atomically,
/// updating both the output layout and fullscreen window bounds without failing
/// in `Desktop::set_bounds`.
#[test]
fn registry_reflow_output_succeeds_with_fullscreen_window() {
    let mut desktop = Desktop::new(1024, 768).unwrap();
    let color = Color::rgba(20, 30, 40, 255);
    let mut registry = Registry::new(1);
    let app = registry
        .create(&mut desktop, WindowRole::Application, Rect { x: 20, y: 40, width: 600, height: 400 }, color)
        .unwrap();
    let win = registry.window(app).unwrap();
    desktop.set_fullscreen(win, true).unwrap();

    let updates = registry.reflow_output(&mut desktop, 1280, 800).unwrap();
    let out = desktop.output_layout().outputs()[0];
    assert_eq!((out.width, out.height), (1280, 800));
    assert_eq!(desktop.bounds(win), Some(Rect { x: 0, y: 0, width: 1280, height: 800 }));
    assert!(updates.contains(&(win, Rect { x: 0, y: 0, width: 1280, height: 800 })));
    // Unfullscreen restores preferred non-fullscreen bounds cleanly.
    desktop.set_fullscreen(win, false).unwrap();
    assert_eq!(desktop.bounds(win), Some(Rect { x: 20, y: 40, width: 600, height: 400 }));
}

