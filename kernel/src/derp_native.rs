// Image-owned derp app policy. Foreign embedding work runs only in owned owner
// callbacks after all Windows/Desktop/Registry borrows and allocator masks end.
use crate::browser_owner::{self, BrowserOwner, IrqMask};
use alloc::{boxed::Box, vec::Vec};
use aluminos_derp::{AppId, Error, Kind, ProducerState, Target, ViewId, Windows};
use aluminos_derp_desktop::{NativeServices, Runtime};
use aluminos_executor::Task;
use core::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};
#[path="derp_feed.rs"]
mod feed;
const MAX_PENDING: usize = 32;
const APP_URL: &[u8] = b"https://aluminos.test/desktop";
struct Check {
    view: ViewId,
    token: u64,
    due: u64,
    failed_start: bool,
}
struct State {
    windows: RefCell<Windows>,
    stopped: RefCell<Vec<ViewId>>,
    checks: RefCell<Vec<Check>>,
    pending: Cell<usize>,
    feed:feed::State,
}
static STATE: AtomicPtr<State> = AtomicPtr::new(ptr::null_mut());
struct Backend;
static BACKEND: Backend = Backend;
static RUNTIME: Runtime<Backend> = Runtime::new(&BACKEND);
aluminos_derp_desktop::export_derp!(RUNTIME);
fn owner() -> &'static BrowserOwner {
    browser_owner::shell_owner()
}
fn state() -> &'static State {
    owner().assert_owner();
    // SAFETY: initialize publishes one leaked owner-local State; never replaced.
    unsafe { STATE.load(Ordering::Acquire).as_ref() }.unwrap_or_else(|| owner().die())
}
unsafe impl NativeServices for Backend {
    type Mask = IrqMask<'static>;
    fn is_owner(&self) -> bool {
        !STATE.load(Ordering::Acquire).is_null()
            && <BrowserOwner as aluminos_browser_interaction::NativeServices>::is_owner(owner())
    }
    fn enter_native(&self) -> Self::Mask {
        owner().irq_mask()
    }
    fn with_windows<R>(
        &self,
        f: impl FnOnce(
            &mut Windows,
            &mut aluminos_desktop::Desktop,
            &mut aluminos_desktop::shell::Registry,
        ) -> R,
    ) -> R {
        let (result, changed) = {
            let mut windows = state().windows.borrow_mut();
            owner().with_desktop_registry(|desktop, registry| {
                let before: Vec<_> = registry.live().collect();
                let focus = desktop.focused();
                let result = f(&mut windows, desktop, registry);
                let changed = focus != desktop.focused() || !before.into_iter().eq(registry.live());
                (result, changed)
            })
        };
        if changed {
            owner().composition_changed();
        }
        result
    }
    fn request_open(
        &self,
        _source: ViewId,
        path: alloc::string::String,
        reader: bool,
    ) -> Result<(), Error> {
        // Full metadata for non-root paths comes through openResolved. The
        // legacy root action remains useful without synchronous host polling.
        if !path.is_empty() {
            return Err(Error::Path);
        }
        enqueue(Job::Open(Target::new("", Kind::Directory, reader)?))
    }
    fn request_open_resolved(&self, _source: ViewId, target: Target) -> Result<(), Error> {
        enqueue(Job::Open(target))
    }
    fn request_reopen(&self, _source: ViewId) -> Result<(), Error> {
        request_reopen_last()
    }
    fn request_close(&self, view: ViewId, token: u64) -> Result<(), Error> {
        enqueue(Job::Stop(view, token))
    }
    fn feed(&self,view:ViewId,command:aluminos_derp_desktop::feed::Command)->Result<aluminos_derp_desktop::feed::Reply,Error>{feed::command(view,command)}
    fn producer_stopped(&self, view: ViewId) -> bool {
        state().stopped.borrow().contains(&view)
    }
}
#[repr(C)]
struct CreateResult {
    status: u32,
    producer: u32,
}
unsafe extern "C" {
    fn aluminos_derp_v1_configure();
    fn aluminos_derp_v1_create(
        view: u64,
        width: u32,
        height: u32,
        url: *const u8,
        length: usize,
    ) -> CreateResult;
    fn aluminos_derp_v1_stop(view: u64) -> u32;
    fn aluminos_derp_v1_forget(view: u64);
    // 1 means producer/callback quiescence, not merely publication suppression.
    fn aluminos_derp_v1_quiescent(view: u64) -> u32;
}
/// Call on owner after its activation and before the launcher admits apps.
pub(crate) fn initialize() -> Result<(), Error> {
    owner().assert_owner();
    {
        let _mask = owner().irq_mask();
        if !STATE.load(Ordering::Acquire).is_null() {
            return Err(Error::State);
        }
        let state = Box::leak(Box::new(State {
            windows: RefCell::new(Windows::new(16, "https://aluminos.test/")?),
            stopped: RefCell::new(Vec::new()),
            checks: RefCell::new(Vec::new()),
            pending: Cell::new(0),
            feed:feed::State::new(),
        }));
        STATE.store(state, Ordering::Release);
    }
    // SAFETY: one-time C++ function-table binding; no native borrow/mask lives.
    unsafe { aluminos_derp_v1_configure() };
    Ok(())
}
pub(crate) fn request_root() -> Result<(), Error> {
    if STATE.load(Ordering::Acquire).is_null() {
        return Err(Error::State);
    }
    enqueue(Job::Open(Target::new("", Kind::Directory, false)?))
}
pub(crate) fn request_reopen_last() -> Result<(), Error> {
    if STATE.load(Ordering::Acquire).is_null() {
        return Err(Error::State);
    }
    let app = {
        let _mask = owner().irq_mask();
        state().windows.borrow().last_closed()
    };
    let Some(app) = app else {
        return Ok(());
    };
    enqueue(Job::Reopen(app))
}
type Launch = (AppId, ViewId, u32, u32);
enum Job {
    FeedPump,
    FeedDrain(aluminos_derp::feed::StopToken),
    FeedFence(aluminos_derp::feed::StopToken),
    Open(Target),
    Reopen(AppId),
    Stop(ViewId, u64),
    Check(ViewId, u64),
    FailedStart(ViewId),
}
struct Capture {
    job: Option<Job>,
}
fn enqueue(job: Job) -> Result<(), Error> {
    let task = {
        let _mask = owner().irq_mask();
        let state = state();
        if state.pending.get() >= MAX_PENDING {
            drop(job);
            return Err(Error::Capacity);
        }
        state.pending.set(state.pending.get() + 1);
        Task {
            capture: Box::into_raw(Box::new(Capture { job: Some(job) })).cast(),
            run: Some(run),
            destroy: Some(destroy),
        }
    };
    // SAFETY: owner-local affine Box, authentic nonthrowing callbacks. Rejection
    // transfers nothing; reclaim the returned native capture outside all borrows.
    if let Err(task) = unsafe { owner().try_enqueue(task) } {
        unsafe { destroy(task.capture) };
        return Err(Error::Capacity);
    }
    Ok(())
}
unsafe extern "C" fn run(pointer: *mut c_void) {
    let job = {
        let _mask = owner().irq_mask();
        unsafe { &mut *pointer.cast::<Capture>() }
            .job
            .take()
            .unwrap_or_else(|| owner().die())
    };
    match job {
        Job::FeedPump=>feed::pump(),
        Job::FeedDrain(token)=>feed::drain(token),
        Job::FeedFence(token)=>feed::fence(token),
        Job::Open(target) => {
            let admitted = {
                let _mask = owner().irq_mask();
                let mut windows = state().windows.borrow_mut();
                owner().with_desktop_registry(|desktop, registry| {
                    let browser = registry
                        .live()
                        .find(|(_, _, _, role, _)| {
                            *role == aluminos_desktop::shell::WindowRole::Browser
                        })
                        .and_then(|(_, _, window, _, _)| desktop.bounds(window))
                        .ok_or(Error::State)?;
                    let bounds = aluminos_desktop::shell::fit_window(desktop, aluminos_scene::Rect {
                        x: browser.x + 16,
                        y: browser.y + 16,
                        width: browser.width.saturating_sub(32).min(720),
                        height: browser.height.saturating_sub(32).min(520),
                    }).map_err(|_|Error::State)?;
                    let app = windows.open(desktop, registry, target, bounds)?;
                    let view = windows.view(registry, app).ok_or(Error::State)?;
                    Ok::<_, Error>((app, view, bounds.width, bounds.height.saturating_sub(36)))
                })
            };
            launch(admitted, false);
        }
        Job::Reopen(app) => {
            let admitted = {
                let _mask = owner().irq_mask();
                let mut windows = state().windows.borrow_mut();
                owner().with_desktop_registry(|desktop, registry| {
                    let view = windows.reopen(desktop, registry, app)?;
                    let bounds = registry
                        .window(app)
                        .and_then(|window| desktop.bounds(window))
                        .ok_or(Error::State)?;
                    Ok((app, view, bounds.width, bounds.height.saturating_sub(36)))
                })
            };
            launch(admitted, true);
        }
        Job::Stop(view, token) => {
            {let _mask=owner().irq_mask();feed::begin_view_stop(view);}

            // SAFETY: owner-only producer stop outside all native borrows/masks.
            let status = unsafe { aluminos_derp_v1_stop(view.0) };
            if status == 0 {
                check_stopped(view, token);
            } else {
                crate::browser_guest::native_failure(format_args!(
                    "derp-native stop view={} status={status} retained",
                    view.0
                ));
            }
        }
        Job::Check(view, token) => check_stopped(view, token),
        Job::FailedStart(view) => retire_failed_start(view),
    }
}
fn launch(admitted: Result<Launch, Error>, reopen: bool) {
    match admitted {
        Ok((app, view, width, height)) => {
            owner().composition_changed();
            // SAFETY: real engine owner, no native borrows/masks; static URL.
            let result = unsafe {
                aluminos_derp_v1_create(view.0, width, height, APP_URL.as_ptr(), APP_URL.len())
            };
            crate::browser_guest::native_failure(format_args!(
                "derp-native launch view={} status={} producer={} app={} reopen={reopen}",
                view.0, result.status, result.producer, app.0
            ));
            if result.status == 0 && result.producer == 1 {
                let window=owner().with_desktop_registry(|_,registry|registry.window(app)).unwrap_or_else(||owner().die());
                owner().shell_focus_view(window);
            }
            if result.status != 0 && result.producer == 0 {
                let rollback = {
                    let _mask = owner().irq_mask();
                    let mut windows = state().windows.borrow_mut();
                    owner().with_desktop_registry(|desktop, registry| {
                        if reopen {
                            windows.abort_unpublished_reopen(
                                desktop,
                                registry,
                                app,
                                ProducerState::NeverStarted,
                            )
                        } else {
                            windows.abort_unpublished(
                                desktop,
                                registry,
                                app,
                                ProducerState::NeverStarted,
                            )
                        }
                    })
                };
                if rollback.is_ok() {
                    owner().composition_changed();
                }
                crate::browser_guest::native_failure(format_args!(
                    "derp-native rollback view={} result={rollback:?}",
                    view.0
                ));
            } else if result.status != 0 {
                retire_failed_start(view);
            }
        }
        Err(error) => crate::browser_guest::native_failure(format_args!(
            "derp-native launch rejected={error:?}"
        )),
    }
}
fn retire_failed_start(view: ViewId) {
    let result = RUNTIME
        .begin_close(view.0)
        .and_then(|token| RUNTIME.finish_close(view.0, token, true));
    if result == Err(Error::Capacity) {
        // No stop capture was admitted; Runtime restored Loading. Retry from
        // native polling so a bounded owner queue cannot strand partial startup.
        let _mask = owner().irq_mask();
        let due =
            <BrowserOwner as aluminos_executor::NativeServices>::now_ms(owner()).saturating_add(2);
        state().checks.borrow_mut().push(Check {
            view,
            token: 0,
            due,
            failed_start: true,
        });
    } else if let Err(error) = result {
        crate::browser_guest::native_failure(format_args!(
            "derp-native failed startup view={} error={error:?} retained",
            view.0
        ));
    }
}
fn check_stopped(view: ViewId, token: u64) {
    // SAFETY: exact owner's nonblocking native embedding query; no borrow/mask.
    match unsafe { aluminos_derp_v1_quiescent(view.0) } {
        1 => {
            {
                let _mask = owner().irq_mask();
                feed::retire_view(view);
                state().stopped.borrow_mut().push(view);
            }
            let result = RUNTIME.complete_close_after_stop(view.0, token);
            crate::browser_guest::native_failure(format_args!(
                "derp-native closed view={} result={result:?}",
                view.0
            ));
            if result.is_ok() {
                // SAFETY: verified stopped, outside all native borrows/masks.
                unsafe { aluminos_derp_v1_forget(view.0) };
                let _mask = owner().irq_mask();
                state().stopped.borrow_mut().retain(|id| *id != view);
            }
        }
        0 => {
            let _mask = owner().irq_mask();
            let due = <BrowserOwner as aluminos_executor::NativeServices>::now_ms(owner())
                .saturating_add(2);
            state().checks.borrow_mut().push(Check {
                view,
                token,
                due,
                failed_start: false,
            });
        }
        status => crate::browser_guest::native_failure(format_args!(
            "derp-native quiescence view={} status={status} retained",
            view.0
        )),
    }
}
/// Native owner poll hook. It schedules work only; no foreign code runs here.
pub(crate) fn poll() {
    if STATE.load(Ordering::Acquire).is_null() {
        return;
    }
    feed::poll();
    let check = {
        let _mask = owner().irq_mask();
        let now = <BrowserOwner as aluminos_executor::NativeServices>::now_ms(owner());
        let mut checks = state().checks.borrow_mut();
        checks
            .iter()
            .position(|c| c.due <= now)
            .map(|i| checks.remove(i))
    };
    if let Some(check) = check {
        let job = if check.failed_start {
            Job::FailedStart(check.view)
        } else {
            Job::Check(check.view, check.token)
        };
        if enqueue(job).is_err() {
            let _mask = owner().irq_mask();
            state().checks.borrow_mut().push(Check {
                due: check.due.saturating_add(2),
                ..check
            });
        }
    }
}
unsafe extern "C" fn destroy(pointer: *mut c_void) {
    owner().assert_owner();
    let _mask = owner().irq_mask();
    // SAFETY: exactly-once executor retirement, or caller-owned rejected task.
    drop(unsafe { Box::from_raw(pointer.cast::<Capture>()) });
    let state = state();
    state.pending.set(
        state
            .pending
            .get()
            .checked_sub(1)
            .unwrap_or_else(|| owner().die()),
    );
}
