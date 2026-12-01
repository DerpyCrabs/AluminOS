// Image-owned derp app policy. Foreign embedding work runs only in owned owner
// callbacks after all Windows/Desktop/Registry borrows and allocator masks end.
use crate::browser_owner::{self, BrowserOwner, IrqMask};
use alloc::{boxed::Box, vec::Vec};
use aluminos_derp::{AppId, Error, Kind, ProducerState, Target, ViewId, Windows};
use aluminos_derp_desktop::{NativeServices,Runtime,ReopenObservation,ReopenStep,ReopenTrace,ReopenJob};
use aluminos_executor::Task;
use core::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};
#[path="derp_feed.rs"]
mod feed;
use aluminos_derp::connection::{Connection,ConnectionGeneration,ServerChoice,Origin,Failure,Command,Snapshot,Switch};
mod native_assets{include!(env!("ALUMINOS_DERP_ASSETS_TABLE"));}
mod native_library{include!(env!("ALUMINOS_DERP_LIBRARY_TABLE"));}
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
    connection:RefCell<Connection>,
    ui_runtime:Cell<Option<(ConnectionGeneration,ViewId)>>,
    switch_view:Cell<Option<ViewId>>,
    switch_queued:Cell<bool>,
    switch_windows:RefCell<Option<Windows>>,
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
    fn with_windows_read<R>(&self,f:impl FnOnce(&Windows,&aluminos_desktop::shell::Registry)->R)->R {
        let windows=state().windows.borrow();
        owner().with_desktop_registry(|_,registry|f(&windows,registry))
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
        enqueue_open(Target::new("", Kind::Directory, reader)?)
    }
    fn request_open_resolved(&self, _source: ViewId, target: Target) -> Result<(), Error> {
        enqueue_open(target)
    }
    fn request_reopen(&self,source:ViewId,observation:&mut ReopenObservation)->Result<(),Error>{
        request_reopen_observed(Some(source),observation)
    }
    fn reopen_trace_enabled(&self)->bool{crate::browser_diagnostics::verbose_diagnostics()}
    fn trace_reopen(&self,source:Option<ViewId>,event:ReopenTrace){
        if !self.reopen_trace_enabled(){return;}
        let installed=!STATE.load(Ordering::Acquire).is_null();let owned=self.is_owner();
        let current_generation=if owned{{let _mask=owner().irq_mask();let generation=state().connection.borrow().generation().0;generation}}else{0};
        // No State/Windows/Registry borrow or allocator mask crosses logging.
        crate::browser_guest::native_failure(format_args!("derp-reopen trace source={} installed={} owner={} current-generation={} event={event:?}",source.map_or(0,|view|view.0),u32::from(installed),u32::from(owned),current_generation));
    }
    fn request_close(&self, view: ViewId, token: u64) -> Result<(), Error> {
        enqueue(Job::Stop(view, token))
    }
    fn feed(&self,view:ViewId,command:aluminos_derp_desktop::feed::Command)->Result<aluminos_derp_desktop::feed::Reply,Error>{feed::command(view,command)}
    fn connection_snapshot(&self,view:ViewId)->Result<Snapshot,Failure>{
        control_view(view)?;state().connection.borrow().snapshot()
    }
    fn connection_command(&self,view:ViewId,command:Command)->Result<(),Failure>{
        control_view(view)?;
        let choice=match command {
            Command::External(origin)=>Some(ServerChoice::External(origin)),
            Command::InOs=>Some(ServerChoice::InOs),Command::Disconnect=>None,
            Command::Retry=>Some(state().connection.borrow().selected().ok_or(Failure::InvalidOrigin)?.try_owned()?),
        };
        begin_switch(choice)
    }
    fn close_veto(&self,_view:ViewId){
        let ticket=state().connection.borrow().ticket();
        if let Some(ticket)=ticket{cancel_switch(ticket,Failure::CloseVeto);}
    }
    fn producer_stopped(&self, view: ViewId) -> bool {
        state().stopped.borrow().contains(&view)
    }
}
#[repr(C)]
struct CreateResult {
    status: u32,
    producer: u32,
    runtime: u32,
}
unsafe extern "C" {
    fn aluminos_derp_v1_configure();
    fn aluminos_derp_v1_create(
        runtime: u64,
        view: u64,
        width: u32,
        height: u32,
        url: *const u8,
        length: usize,
    ) -> CreateResult;
    fn aluminos_derp_v1_retire_runtime(runtime:u64)->u32;
    fn aluminos_derp_v1_stop(view: u64) -> u32;
    fn aluminos_derp_v1_request_close(view:u64)->u32;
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
            windows: RefCell::new(Windows::memory_backed("https://aluminos.test/")?),
            stopped: RefCell::new(Vec::new()),
            checks: RefCell::new(Vec::new()),
            pending: Cell::new(0),
            feed:feed::State::new(),
            // The default is the explicitly external authenticated fixture;
            // selecting InOs never aliases this host endpoint.
            connection:RefCell::new(Connection::external(Origin::parse("https://aluminos.test").map_err(|_|Error::State)?)),
            ui_runtime:Cell::new(None),
            switch_view:Cell::new(None),switch_queued:Cell::new(false),switch_windows:RefCell::new(None),
        }));
        STATE.store(state, Ordering::Release);
        match install_local_frontend(native_assets::ASSETS){
            Ok(true)=>crate::browser_guest::native_failure(format_args!("derp-local installed frontend-manifest={} files={} library-manifest={} library-files={} storage=volatile-native",native_assets::MANIFEST_SHA256,native_assets::ASSETS.len(),native_library::MANIFEST_SHA256,native_library::FILES.len())),
            Ok(false)=>{},
            Err(error)=>crate::browser_guest::native_failure(format_args!("derp-local installation rejected={error:?}; native choice unavailable")),
        }
    }
    // SAFETY: one-time C++ function-table binding; no native borrow/mask lives.
    unsafe { aluminos_derp_v1_configure() };
    Ok(())
}
fn install_local_frontend(assets:&'static[(&'static str,&'static str,&'static[u8])])->Result<bool,Error>{
    install_local_resources(assets,native_library::FILES)
}
fn install_local_resources(assets:&'static[(&'static str,&'static str,&'static[u8])],files:&'static[(&'static str,&'static[u8])])->Result<bool,Error>{
    if assets.is_empty(){return Ok(false);}
    let _mask=owner().irq_mask();
    if owner().state(|state|state.local_available()){return Err(Error::State);}
    use aluminos_filesystem::{Filesystem,Error as FsError};
    let map_error=|error|match error{FsError::NoSpace=>Error::Capacity,_=>Error::State};
    // Private until every resource and the frontend route have been admitted.
    // A rejected path/allocation drops this candidate without changing service
    // availability or publishing a partial namespace.
    let mut volume=aluminos_filesystem::resource::ResourceVolume::empty(usize::MAX);
    for(path,bytes)in files{
        for(index,_)in path.match_indices('/').skip(1){let parent=&path[..index];match volume.metadata(parent){Ok(metadata)if metadata.kind==aluminos_filesystem::NodeKind::Directory=>{},Ok(_)=>return Err(Error::State),Err(FsError::NotFound)=>volume.create_dir(parent).map_err(map_error)?,Err(error)=>return Err(map_error(error))}}
        volume.install_file(path,bytes).map_err(map_error)?;
    }
    let library=aluminos_derp::native_backend::Library::new(volume,"/",true).map_err(|error|match error{aluminos_derp::native_backend::BackendError::Capacity=>Error::Capacity,_=>Error::State})?;
    let route=aluminos_derp_desktop::web_route::Route::new(library,assets).map_err(|error|match error{aluminos_derp_desktop::web_route::Error::Capacity=>Error::Capacity,_=>Error::State})?.with_file_creation().with_file_transfer().with_retained_targets();
    owner().state(|state|state.install_local(route)).map_err(|_|Error::State)?;
    // This is the sole production publication, after all three are installed.
    state().connection.borrow_mut().native_installed();Ok(true)
}
pub(crate) fn request_root() -> Result<(), Error> {
    if STATE.load(Ordering::Acquire).is_null() {
        return Err(Error::State);
    }
    enqueue_open(Target::new("", Kind::Directory, false)?)
}
#[cfg(test)]
pub(crate) fn request_reopen_last() -> Result<(), Error> {
    request_reopen_observed(None,&mut ReopenObservation::default())
}
fn request_reopen_observed(source:Option<ViewId>,observation:&mut ReopenObservation)->Result<(),Error>{
    *observation=ReopenObservation{step:ReopenStep::State,..ReopenObservation::default()};
    if STATE.load(Ordering::Acquire).is_null() {
        return Err(Error::State);
    }
    observation.step=ReopenStep::Connection;
    if !state().connection.borrow().can_launch(){return Err(Error::State);}
    let generation=state().connection.borrow().generation();
    observation.generation=Some(generation.0);
    let app = {
        let _mask = owner().irq_mask();
        state().windows.borrow().last_closed()
    };
    let Some(app) = app else {
        observation.step=ReopenStep::NoHistory;
        return Ok(());
    };
    observation.app=Some(app.0);
    let (stamp,url)={
        let _mask=owner().irq_mask();
        observation.step=ReopenStep::Target;
        let target=if local_generation()==Some(generation){observation.step=ReopenStep::WindowsBorrow;let windows=state().windows.try_borrow().map_err(|_|Error::State)?;observation.step=ReopenStep::ClosedTarget;let target=windows.closed_target(app)?;observation.step=ReopenStep::Target;Some(Target::new(&target.path,target.kind,target.reader)?)}else{None};
        observation.step=ReopenStep::Stamp;let stamp=prepare_launch(generation,target.as_ref())?;observation.revision=stamp.native_revision;
        observation.step=ReopenStep::Url;(stamp,selected_app_url()?)
    };
    observation.step=ReopenStep::Enqueue;
    enqueue(Job::Reopen(app,stamp,url,source))?;observation.step=ReopenStep::Queued;Ok(())
}
type Launch = (AppId, ViewId, u32, u32, ViewId);
fn ui_runtime(registry:&mut aluminos_desktop::shell::Registry,generation:ConnectionGeneration)->Result<ViewId,Error>{
    if let Some((current,id))=state().ui_runtime.get(){if current==generation{return Ok(id);}}
    let id=registry.allocate_surface_view().map_err(|_|Error::Capacity)?;
    state().ui_runtime.set(Some((generation,id)));
    Ok(id)
}
// Native allocations may cross the foreign execution context only as owned
// values. Rejected/stale jobs release them under their native allocator mask.
struct Owned<T>(Option<T>);
impl<T> Owned<T>{fn as_ref(&self)->&T{self.0.as_ref().unwrap_or_else(||owner().die())}}
impl<T> Drop for Owned<T>{fn drop(&mut self){let _mask=owner().irq_mask();drop(self.0.take());}}

#[derive(Clone,Copy)]
struct LaunchStamp{generation:ConnectionGeneration,native_revision:Option<u64>}
enum Job {
    FeedPump,
    FeedDrain(aluminos_derp::feed::StopToken),
    FeedFence(aluminos_derp::feed::StopToken),
    Switch(Switch),
    Open(Owned<Target>,LaunchStamp,Owned<alloc::string::String>),
    Reopen(AppId,LaunchStamp,Owned<alloc::string::String>,Option<ViewId>),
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
        let pending=state.pending.get().checked_add(1).ok_or(Error::Exhausted)?;
        state.pending.set(pending);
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
        Job::Switch(ticket)=>run_switch(ticket),
        Job::Open(mut target,stamp,url) => {
            if !current_launch(stamp){return;}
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
                    let anchor = desktop.focused().and_then(|window| desktop.bounds(window)).unwrap_or(browser);
                    let output=aluminos_desktop::shell::active_output(desktop);
                    let bounds = aluminos_desktop::shell::fit_on_output(aluminos_scene::Rect {
                        x: anchor.x.saturating_add(16),
                        y: anchor.y.saturating_add(16),
                        width: browser.width.saturating_sub(32).min(720),
                        height: browser.height.saturating_sub(32).min(520),
                    },output).map_err(|_|Error::State)?;
                    let runtime = ui_runtime(registry,stamp.generation)?;
                    let app = windows.open(desktop, registry, target.0.take().unwrap_or_else(||owner().die()), bounds)?;
                    let view = windows.view(registry, app).ok_or(Error::State)?;
                    Ok::<_, Error>((app, view, bounds.width, bounds.height.saturating_sub(36), runtime))
                })
            };
            launch(admitted, false,url.as_ref());
        }
        Job::Reopen(app,stamp,url,source) => {
            let freshness=launch_freshness(stamp);
            if freshness!=ReopenJob::Current{BACKEND.trace_reopen(source,ReopenTrace::Job{app:app.0,generation:stamp.generation.0,revision:stamp.native_revision,outcome:freshness});return;}
            let admitted = {
                let _mask = owner().irq_mask();
                let mut windows = state().windows.borrow_mut();
                owner().with_desktop_registry(|desktop, registry| {
                    let runtime = ui_runtime(registry,stamp.generation)?;
                    let view = windows.reopen(desktop, registry, app)?;
                    let bounds = registry
                        .window(app)
                        .and_then(|window| desktop.bounds(window))
                        .ok_or(Error::State)?;
                    Ok((app, view, bounds.width, bounds.height.saturating_sub(36), runtime))
                })
            };
            BACKEND.trace_reopen(source,ReopenTrace::Job{app:app.0,generation:stamp.generation.0,revision:stamp.native_revision,outcome:ReopenJob::Current});
            launch(admitted, true,url.as_ref());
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
fn launch(admitted: Result<Launch, Error>, reopen: bool,url:&str) {
    match admitted {
        Ok((app, view, width, height, runtime)) => {
            owner().composition_changed();
            // SAFETY: real owner, owned URL retained through the synchronous call.
            let result = unsafe {
                aluminos_derp_v1_create(runtime.0, view.0, width, height, url.as_ptr(), url.len())
            };
            crate::browser_guest::native_failure(format_args!(
                "derp-native launch view={} status={} producer={} app={} reopen={reopen}",
                view.0, result.status, result.producer, app.0
            ));
            if result.runtime == 0 { state().ui_runtime.set(None); }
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
    poll_switch();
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

fn control_view(view:ViewId)->Result<(),Failure>{
    let valid=owner().state(|state|state.is_shell_view(view.0));
    if valid{Ok(())}else{Err(Failure::Stale)}
}
fn prepare_launch(generation:ConnectionGeneration,target:Option<&Target>)->Result<LaunchStamp,Error>{
    // Caller owns the native allocator mask. Release all Root Windows borrows
    // before entering State; this path never runs from State::start/poll.
    let native_revision=if local_generation()==Some(generation){
        Some(owner().state(|state|state.local_launch_revision(generation,target.ok_or(Error::State)?)))
    }else{None};
    Ok(LaunchStamp{generation,native_revision:match native_revision{Some(revision)=>Some(revision?),None=>None}})
}
fn current_launch(stamp:LaunchStamp)->bool{
    launch_freshness(stamp)==ReopenJob::Current
}
fn launch_freshness(stamp:LaunchStamp)->ReopenJob{
    let _mask=owner().irq_mask();
    {let connection=state().connection.borrow();if connection.generation()!=stamp.generation{return ReopenJob::Generation;}if !connection.can_launch(){return ReopenJob::Connection;}}
    // State borrow ends before ANY Windows/Registry/factory admission. No
    // callback/yield spans this freshness check and the following admission.
    if stamp.native_revision.is_none_or(|revision|owner().state(|state|state.local_launch_current(stamp.generation,revision))){ReopenJob::Current}else{ReopenJob::Revision}
}
pub(crate) fn local_generation()->Option<ConnectionGeneration>{
    if STATE.load(Ordering::Acquire).is_null(){return None;}
    let connection=state().connection.borrow();
    matches!(connection.selected(),Some(ServerChoice::InOs)).then_some(connection.generation())
}
/// Called while BrowserOwner::State is already borrowed. Use only the direct
/// typed Root Windows reference; never re-enter owner.state/desktop_registry.
pub(crate) fn try_with_local_windows<R>(generation:ConnectionGeneration,operation:impl FnOnce(&mut Windows)->R)->Result<R,Error>{
    if STATE.load(Ordering::Acquire).is_null(){return Err(Error::State);}
    let root=state();
    {let connection=root.connection.try_borrow().map_err(|_|Error::State)?;if connection.generation()!=generation||!matches!(connection.selected(),Some(ServerChoice::InOs)){return Err(Error::State);}}
    let mut windows=root.windows.try_borrow_mut().map_err(|_|Error::State)?;
    if windows.namespace()!=aluminos_derp_desktop::web_route::NAMESPACE{return Err(Error::Namespace);}
    // Old generation remains authoritative during app close flush/veto/drain;
    // can_launch is deliberately not required here. Route checks its own epoch.
    Ok(operation(&mut windows))
}
fn selected_app_url()->Result<Owned<alloc::string::String>,Error>{
    let _mask=owner().irq_mask();
    let connection=state().connection.borrow();
    let url=match connection.selected(){Some(ServerChoice::External(origin))=>origin.app_url()?,Some(ServerChoice::InOs)=>{let source=aluminos_derp_desktop::web_route::APP_URL;let mut url=alloc::string::String::new();url.try_reserve_exact(source.len()).map_err(|_|Error::Capacity)?;url.push_str(source);url},None=>return Err(Error::State)};
    Ok(Owned(Some(url)))
}
fn enqueue_open(target:Target)->Result<(),Error>{
    let target=Owned(Some(target));
    let generation={let c=state().connection.borrow();if !c.can_launch(){return Err(Error::State);}c.generation()};
    let (stamp,url)={let _mask=owner().irq_mask();(prepare_launch(generation,Some(target.as_ref()))?,selected_app_url()?)};
    enqueue(Job::Open(target,stamp,url))
}
fn begin_switch(choice:Option<ServerChoice>)->Result<(),Failure>{
    let ticket=state().connection.borrow_mut().begin(choice)?;
    // Reserve the replacement namespace before closing any old producer. No
    // allocation may fail after the old native route has begun draining.
    let windows={let connection=state().connection.borrow();let namespace=match connection.pending_choice(){Some(ServerChoice::External(origin))=>origin.as_str(),Some(ServerChoice::InOs)=>aluminos_derp_desktop::web_route::NAMESPACE,None=>"disconnected"};Windows::memory_backed(namespace)};
    let windows=match windows{Ok(windows)=>windows,Err(_)=>{cancel_switch(ticket,Failure::Capacity);return Err(Failure::Capacity);}};
    *state().switch_windows.borrow_mut()=Some(windows);
    if enqueue(Job::Switch(ticket)).is_err(){cancel_switch(ticket,Failure::Capacity);return Err(Failure::Capacity);}
    state().switch_queued.set(true);Ok(())
}
fn cancel_switch(ticket:Switch,error:Failure){
    let _mask=owner().irq_mask();if state().connection.borrow_mut().cancel(ticket,error){state().switch_windows.borrow_mut().take();state().switch_view.set(None);state().switch_queued.set(false);}
}
fn live_app(view:Option<ViewId>)->Option<ViewId>{
    let windows=state().windows.borrow();
    owner().with_desktop_registry(|_,registry|registry.live().find_map(|(_,id,_,_,_)|{
        if view.is_none_or(|view|view==id)&&windows.app_for_view(registry,id).is_ok(){Some(id)}else{None}
    }))
}
fn poll_switch(){
    let ticket=state().connection.borrow().ticket();
    if let Some(ticket)=ticket {
        if state().switch_queued.get(){return;}
        if let Some(view)=state().switch_view.get(){if live_app(Some(view)).is_some(){return;}}
        if enqueue(Job::Switch(ticket)).is_ok(){state().switch_queued.set(true);}
    }
}
fn run_switch(ticket:Switch){
    let close_view={
        let _mask=owner().irq_mask();
        if state().connection.borrow().ticket()!=Some(ticket){return;}
        state().switch_queued.set(false);
        if let Some(view)=state().switch_view.get(){if live_app(Some(view)).is_some(){return;}}
        let view=live_app(None);
        state().switch_view.set(view);
        view
    };
    if let Some(view)=close_view{
        // SAFETY: owned view and static callback, after every native borrow/mask.
        let status=unsafe{aluminos_derp_v1_request_close(view.0)};
        if status!=0{cancel_switch(ticket,Failure::CloseVeto);}
        return;
    }
    let runtime={let _mask=owner().irq_mask();state().ui_runtime.get()};
    if let Some((_,runtime))=runtime {
        // SAFETY: all old windows joined; service shutdown runs on the owner
        // outside native borrows and includes asynchronous JS finalizers.
        if unsafe{aluminos_derp_v1_retire_runtime(runtime.0)}!=1{return;}
        let _mask=owner().irq_mask();state().ui_runtime.set(None);
    }
    let _mask=owner().irq_mask();
    if state().connection.borrow().ticket()!=Some(ticket){return;}
    if state().switch_windows.borrow().is_none(){cancel_switch(ticket,Failure::Stale);return;}
    let previous=state().connection.borrow().generation();
    let retired=owner().state(|state|{state.local_stop(previous);state.local_retired(previous)});
    if !retired{return;}
    let windows=state().switch_windows.borrow_mut().take().unwrap();
    let committed=state().connection.borrow_mut().commit(ticket,true);
    if let Err(error)=committed{state().connection.borrow_mut().failed(previous,error);return;}
    *state().windows.borrow_mut()=windows;
    feed::reset_after_retirement();state().switch_view.set(None);
    if let Some(generation)=local_generation(){if let Err(error)=owner().state(|state|state.local_activate(generation)){
        let error=match error{aluminos_derp_desktop::web_route::Error::Capacity=>Failure::Capacity,aluminos_derp_desktop::web_route::Error::Unavailable=>Failure::InOsUnavailable,aluminos_derp_desktop::web_route::Error::NotDrained=>Failure::NotDrained,_=>Failure::Stale};state().connection.borrow_mut().failed(generation,error);
    }}
    drop(_mask);owner().composition_changed();
}

/// Read by the existing shell metadata tick; no redraw, allocation or JS call.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_derp_v1_connection_revision()->u64{
    owner().assert_owner();
    if STATE.load(Ordering::Acquire).is_null(){return 0;}
    let _mask=owner().irq_mask();state().connection.borrow().revision()
}
