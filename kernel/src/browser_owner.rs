//! Desktop services and the compositor share an immutable owner identity.
use aluminos_scheduler::Thread;
use crate::{
    acpi_host::BootstrapHost,
    browser_services::{Inputs, State},
    thread_runtime::ClockIrq,
};
use alloc::{collections::VecDeque, vec::Vec};
use aluminos_input::InputSource;
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_executor::{Activation, Task as BrowserTask, NativeServices, Runtime};
use aluminos_scheduler::{ThreadId, home::Access};
use crate::executor_wake::ExecutorWake;
use core::{
    cell::RefCell,
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
};

unsafe extern "C" {
    fn aluminos_libc_thread_create(
        stack: usize,
        entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn pthread_join(thread: *mut c_void, out: *mut *mut c_void) -> i32;
}

extern "C" fn run_compositor(_: *mut c_void) -> *mut c_void {
    aluminos_compositor_v1_enter();
    shell_owner().compositor_ready.store(true, Ordering::Release);
    while aluminos_compositor_v1_tick() != 2 {}
    ptr::null_mut()
}

static INPUT_POLL_TICKS: AtomicU64 = AtomicU64::new(0);
static INPUT_DEVICES_COUNT: AtomicUsize = AtomicUsize::new(0);
static INPUT_POLL_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static INPUT_PHYS_EVENTS: AtomicU64 = AtomicU64::new(0);
static INPUT_LAST_POLL_MS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn describe_input(out: &mut alloc::string::String) {
    use core::fmt::Write;
    let _ = writeln!(
        out,
        "input-poll ticks={} devices={} cpu={} phys_events={} last_ms={}",
        INPUT_POLL_TICKS.load(Ordering::Relaxed),
        INPUT_DEVICES_COUNT.load(Ordering::Relaxed),
        INPUT_POLL_CPU.load(Ordering::Relaxed),
        INPUT_PHYS_EVENTS.load(Ordering::Relaxed),
        INPUT_LAST_POLL_MS.load(Ordering::Relaxed),
    );
    crate::ps2_device::describe(out);
    crate::lpss_i2c_device::describe(out);
}
#[path="compositor_deadline.rs"]
mod compositor_deadline;

pub const QUEUE_CAPACITY: usize = 1024;
pub type OwnerRuntime = Runtime<BrowserOwner, QUEUE_CAPACITY>;
#[path="shell_frames.rs"]
pub(crate) mod shell_frames;
pub struct Hooks {
    pub context: fn() -> bool,
    pub fatal: fn() -> !,
}
pub struct IrqMask<'a> {
    host: &'a BootstrapHost,
    saved: Option<InterruptState>,
}
impl Drop for IrqMask<'_> {
    fn drop(&mut self) {
        if let Some(s) = self.saved.take() {
            self.host.restore_interrupts(s)
        }
    }
}
pub struct BrowserOwner {
    filesystem: &'static crate::personality_backend::Backend,
    host: &'static BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    wake: ExecutorWake,
    hooks: Hooks,
    state: crate::local_lock::LocalLock<State>,
    gpu:Option<core::cell::UnsafeCell<crate::browser_gpu::Backend>>,
    // Snapshot before moving the device to its exclusive compositor owner.
    display_irq:Option<(usize,aluminos_platform::IrqSource)>,
    refresh_request:AtomicU64,
    output_timing:Vec<(u64,AtomicU64,Vec<u32>)>,
    // 0 running, 1 stop requested, 2 resources reclaimed. Only the compositor
    // writes completion, after retiring the last submitted frame.
    compositor_stop:AtomicU64,
    interaction: RefCell<aluminos_interaction::Interaction>,
    inputs: spin::Mutex<NativeSeat>,
    usb_consumer:spin::Mutex<(bool,Option<crate::usb_storage_probe::Probe>)>,
    usb_services:spin::Mutex<Vec<crate::usb_service::Running>>,
    runtime: Activation<BrowserOwner, QUEUE_CAPACITY>,
    shell_frames:spin::Mutex<shell_frames::Frames>,
    compositor:AtomicU64,
    compositor_thread: AtomicPtr<c_void>,
    compositor_ready: AtomicBool,
    compositor_epoch:AtomicU64,
    compositor_wait:spin::Once<ExecutorWake>,
    foreground_wake:core::sync::atomic::AtomicBool,
    next_tick: AtomicU64,
}
struct NativeSeat {
    devices: alloc::vec::Vec<crate::input_device::NativeInput>,
    routing: crate::browser_input::Seat,
    leds:u8,
    pending: VecDeque<crate::browser_input::Command>,
    delivery: crate::browser_input::Delivery,
    deferred_batches:Vec<Vec<aluminos_input::Event>>,
    deferred_start:Option<u64>,
}
// The filesystem and interaction state are only accessed on the foreground owner.
// compositor under IRQ-masked mutexes; neither lock spans foreign execution.
// ExecutorWake resolves only the calling CPU's scheduler, never a remote Core.
unsafe impl Sync for BrowserOwner {}
impl BrowserOwner {
    pub(crate) fn submit_shell_frame(&self,view:u64,revision:u64,regions:Vec<aluminos_scene::Rect>,controls:Vec<(u64,aluminos_scene::Rect)>)->bool {
        self.assert_owner();
        if view!=2 {
            return self.state(|s| {
                if !s.decoration_views.contains_key(&view) || revision!=s.applied_configure(view) {return false;}
                let configure=s.applied_configure(view);
                s.decoration_regions.insert(view,(configure,controls));true
            });
        }
        let frame=self.state(|s| {
            // Captured regions belong to the root viewport. Window movement
            // stays compositor-owned and cannot invalidate this local raster.
            if revision!=s.shell_viewport_revision {return None;}
            s.desktop.set_shell_interactive_regions(regions).ok()?;
            s.desktop.capture_shell_frame().ok()
        });
        let Some(mut frame)=frame else{
            let _mask=self.irq_mask();self.shell_frames.lock().invalidate_layout();return false;
        };
        frame.controls=controls;
        let _mask=self.irq_mask();self.shell_frames.lock().submit(frame);true
    }
    /// # Safety
    /// Host/Frames/scheduler/device/network/window must be the real admitted resources.
    /// Frames and their unchanged Normal WB RW/NX mappings remain retained.
    /// Called on the registered foreground task (never dispatcher); owner is
    /// its authentic Thread::id. Context hook proves admitted fixed foreground homes, outside
    /// IRQ/panic and without migration. Local remains sole-CPU; Homes must
    /// authenticate every producer. All RefCell/device services remain owner-only. Hooks cannot allocate, yield or reenter.
    /// Leak/pin this owner forever before activation; no unwinding/foreign exit
    /// across service calls. Dispatcher drives Host timers and Scheduler::run.
    pub unsafe fn new(
        host: &'static BootstrapHost,
        frames: &'static crate::frame_owner::Frames,
        scheduler: impl Into<Access<ClockIrq<'static>>>,
        owner: ThreadId,
        hooks: Hooks,
        devices: alloc::vec::Vec<crate::input_device::NativeInput>,
        filesystem: &'static crate::personality_backend::Backend,
        mut inputs: Inputs,
    ) -> Self {
        let scheduler=scheduler.into();
        if !(hooks.context)() || scheduler.current().map(|s|s.current_id()) != Ok(owner) {
            (hooks.fatal)()
        }
        let saved = host.disable_interrupts();
        let mask = IrqMask {
            host,
            saved: Some(saved),
        };
        let wake = ExecutorWake::new(scheduler,owner).unwrap_or_else(|_| (hooks.fatal)());
        let runtime = Activation::new(hooks.fatal);
        let output_timing = inputs.gpu.as_ref().map(|device| {
            (0..device.output_count()).map(|index| {
                let (display,head,mode)=device.output_mode(index).unwrap_or_else(|_|(hooks.fatal)());
                let rate=mode.refresh_millihz().filter(|rate|*rate!=0).unwrap_or_else(||(hooks.fatal)());
                ((u64::from(display)<<32)|u64::from(head),AtomicU64::new(u64::from(rate)),device.refresh_choices(index))
            }).collect()
        }).unwrap_or_default();
        let display_irq=match inputs.gpu.as_ref() {
            Some(crate::browser_gpu::Device::Nvidia(device))=>aluminos_display::Display::wake_source(&**device),
            Some(crate::browser_gpu::Device::Intel(..))=>None,
            None=>inputs.display.wake_source(),
        };
        let gpu=inputs.gpu.take().map(|d|core::cell::UnsafeCell::new(crate::browser_gpu::Backend::new(d,host)));
        let state=State::new(inputs).unwrap_or_else(|_|(hooks.fatal)());
        if gpu.is_none() {
            crate::desktop_window::install_software(aluminos_desktop::shell::active_output(&state.desktop));
        }
        let result = Self {
            host,
            frames,
            filesystem,
            wake,
            hooks,
            state: crate::local_lock::LocalLock::new(state),
            gpu,
            display_irq,
            output_timing,
            refresh_request:AtomicU64::new(0),
            compositor_stop:AtomicU64::new(0),
            usb_consumer:spin::Mutex::new((false,None)),
            usb_services:spin::Mutex::new(Vec::new()),
            runtime,
            shell_frames:spin::Mutex::new(shell_frames::Frames::new()),
            compositor:AtomicU64::new(0),
            compositor_thread: AtomicPtr::new(ptr::null_mut()),
            compositor_ready: AtomicBool::new(false),
            compositor_epoch:AtomicU64::new(0),
            compositor_wait:spin::Once::new(),
            foreground_wake:core::sync::atomic::AtomicBool::new(false),
            next_tick: AtomicU64::new(0),
            interaction:RefCell::new(aluminos_interaction::Interaction::new()),
            inputs:spin::Mutex::new(NativeSeat {devices,routing:crate::browser_input::Seat::new(),leds:0,pending:VecDeque::new(),delivery:crate::browser_input::Delivery::default(),deferred_batches:Vec::new(),deferred_start:None}),
        };
        drop(mask);
        result
    }
    pub(crate) fn system_resources(&self) -> aluminos_native_services::SystemResources {
        crate::personality_backend::read_system_resources(self.host, self.frames)
    }
    pub(crate) fn cpu_time(&self, cpu: usize) -> Option<aluminos_native_services::CpuTime> {
        crate::smp_runtime::cpu_time(cpu, self.host)
    }
    #[track_caller]
    pub fn die(&self) -> ! {
        let loc = core::panic::Location::caller();
        crate::boot_journal::record_reason(format_args!("browser-owner at {loc}"));
        crate::browser_guest::native_failure(format_args!("owner-failure at={loc}"));
        (self.hooks.fatal)()
    }
    #[track_caller]
    fn check(&self) {
        if !(self.hooks.context)() {
            self.die()
        }
    }
    pub(crate) fn shell_resize_view(&self,window:aluminos_desktop::WindowId,generation:u64,width:u32,height:u32) {
        let _mask=self.irq_mask();self.inputs.lock().pending.push_back(crate::browser_input::Command::ViewResize{window,generation,width,height});
    }
    /// Notify after a native Desktop/Registry mutation. Call only after the
    /// composition closure ends; no foreign callback is made under its borrow.
    pub(crate) fn composition_changed(&self) {
        self.assert_owner();
        let (focused,surfaces)=self.state(|s|{
            s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision");
            s.render();s.present_output(self.host).unwrap_or_else(|_|self.die());
            (s.desktop.focused(),s.decoration_views.keys().copied().chain(s.desktop.popup_views()).collect::<alloc::vec::Vec<_>>())
        });
        let _mask=self.irq_mask();let mut input=self.inputs.lock();
        let NativeSeat{routing,pending,..}=&mut *input;
        routing.retain_surfaces(&surfaces,pending);
        routing.composition_focus(focused,None,pending);
    }
    pub(crate) fn shell_focus_view(&self,window:aluminos_desktop::WindowId) {
        self.workspace_focus(Some(window));
    }
    pub(crate) fn workspace_focus(&self,window:Option<aluminos_desktop::WindowId>) {
        let _mask=self.irq_mask();let mut input=self.inputs.lock();
        let NativeSeat{routing,pending,..}=&mut *input;
        routing.focus_view(window,None,pending);
    }
    pub(crate) fn filesystem(&self) -> &crate::personality_backend::Backend {
        self.assert_owner();
        self.filesystem
    }
    pub(crate) fn attach_shell(&self,view:u64) {
        self.assert_owner();
        self.state(|s|s.attach_shell(view));
        let _mask=self.irq_mask();
        self.inputs.lock().routing.enable_shell();
    }
    #[track_caller]
    pub fn assert_owner(&self) {
        self.check();
        if !self.wake.is_owner().unwrap_or_else(|_|self.die()) {
            self.die()
        }
    }
    fn assert_state_context(&self) {
        self.check();
        if self.compositor.load(Ordering::Acquire)==self.wake.current_id().unwrap_or_else(|_|self.die()).get() {return;}
        self.assert_owner();
    }
    /// Adopt producer pixels and route the same tick's input before one render.
    /// The caller owns State and the input queue; acknowledgements follow the
    /// shared presentation, never the intermediate producer-only desktop.
    fn composite_frame(&self,s:&mut State,
        frames:&mut Vec<shell_frames::Ready>,
        input:impl FnOnce(&mut State)->Option<(u64,bool)>)->bool {
        let mut published=Vec::with_capacity(frames.len());
        while let Some(ready)=frames.pop() {
            let view=ready.capture.view;
            let revision=ready.revision;
            if !s.accepts_view(view) {continue;}
            if !s.adopt_image(view,ready.image,Some(ready.capture)).unwrap_or_else(|_|{crate::browser_guest::native_failure(format_args!("compositor-publication view={view}"));self.die()}) {continue;}
            published.push((view,revision));
        }
        let input=input(s);
        let redraw=input.is_some_and(|(_,redraw)|redraw);
        let render=!published.is_empty() || redraw;
        // Closing or hiding a window may have rendered the exposed desktop
        // before this batch, with no producer left to submit another frame.
        let present=render || s.has_output_damage();
        if present {
            if render {s.render();}
            if let Some((start,true))=input {crate::ux_trace::record(self.host.now_ns(),41,0,start,0);}
            s.queue_output(self.host,crate::browser_services::FrameSignals {publications:published,inputs:input.into_iter().collect()}).unwrap_or_else(|_|self.die());
        } else if let Some((start,redraw))=input {
            crate::ux_trace::record(self.host.now_ns(),42,0,start,u64::from(redraw));
        }
        present || input.is_some()
    }
    pub fn irq_mask(&self) -> IrqMask<'_> {
        self.check();
        IrqMask {
            host: self.host,
            saved: Some(self.host.disable_interrupts()),
        }
    }
    pub(crate) fn notify_http(&self) { self.runtime.get().notify_source(); }
    pub(crate) fn notify_input(&self) {
        if self.gpu.is_none() {
            self.runtime.get().notify_source();
        }
        self.notify_compositor();
    }
    pub(crate) fn wake_foreground(&self) {
        self.foreground_wake.store(true, Ordering::Release);
        self.runtime.get().notify_source();
        self.notify_compositor();
    }
    pub(crate) fn display_wake_source(&self)->Option<(usize,aluminos_platform::IrqSource)> {
        self.display_irq
    }
    pub(crate) fn notify_compositor(&self) {
        self.compositor_epoch.fetch_add(1,Ordering::Release);
        if let Some(wake)=self.compositor_wait.get() {wake.notify().unwrap_or_else(|_|self.die());}
    }
    pub(crate) fn quit_after_producers(&self) {
        self.assert_owner();self.shutdown();self.runtime.get().request_quit();
    }
    /// Outer lifecycle only: call shutdown and stop/join all foreign producers
    /// first. Executor retirement is a snapshot, not an enqueue prohibition.
    /// An active callback/destructor makes this return false; never free its
    /// dependencies until this returns true and native worker join completes.
    pub(crate) fn retire_http_after_quit(&self) -> bool {
        self.assert_owner();
        let runtime = self.runtime.get();
        if !runtime.quit_requested() { self.die(); }
        runtime.dispatch_one(); // quit only destroys queued captures, never runs them
        if !runtime.retired_after_quit() { return false; }
        self.state(|s| s.retire_http())
    }
    /// Ensure capacity for one contiguous raster allocation before entering the registry.
    /// This is explicit desktop resource growth, never an allocator hook.
    pub(crate) fn ensure_heap(&self, bytes: usize) -> Result<(),()> {
        self.check();
        crate::heap_growth::ensure_bytes(self.frames, bytes).map_err(|_| ())
    }
    /// Runtime must have been constructed with precisely this owner. Immutable
    /// one-time activation after both objects are immortal, before ABI exports.
    /// # Safety
    /// `runtime` was constructed from this exact owner, and no ABI calls or
    /// producers can enter until this installation and parent export slots finish.
    pub unsafe fn activate(&'static self, runtime: &'static OwnerRuntime) {
        self.assert_owner();
        self.runtime.install(runtime);
        SERVICES.call_once(|| self);
    }
    pub(crate) fn enter_native(&self) -> IrqMask<'_> {
        self.assert_owner();
        self.irq_mask()
    }
    pub(crate) fn with_interaction<R>(&self, f:impl FnOnce(&mut aluminos_interaction::Interaction)->R)->R {
        self.assert_owner();
        f(&mut self.interaction.try_borrow_mut().unwrap_or_else(|_|self.die()))
    }
    fn immortal(&self)->&'static Self { shell_owner() }
    pub(crate) fn dispatch_desktop(&self) {
        self.next_tick.store(self.host.now_ns().saturating_add(16_000_000),Ordering::Relaxed);
        self.runtime.get().dispatch_one();
    }
    pub(crate) fn start_compositor(&self) {
        use aluminos_libc_thread_runtime::NativeServices as _;
        self.assert_owner();
        if self.has_gpu() {
            let threads = crate::application_runtime::THREADS.get();
            let home = threads.current_home().expect("GPU owner CPU");
            let mut handle = ptr::null_mut();
            let previous = threads.exchange_creation_home(Some(home)).expect("compositor CPU");
            // SAFETY: libc installs TLS for Mesa. The owner lives through the sole join.
            let rc = unsafe { aluminos_libc_thread_create(8 << 20, run_compositor, ptr::null_mut(), &mut handle) };
            threads.exchange_creation_home(previous).expect("restore creation CPU");
            assert_eq!(rc, 0);
            self.compositor_thread.store(handle, Ordering::Release);
            while !self.compositor_ready.load(Ordering::Acquire) {
                crate::browser_guest::current_scheduler().yield_now();
            }
        }
    }
    pub(crate) fn join_compositor(&self) {
        self.assert_owner();
        if self.has_gpu() {
            self.request_compositor_stop();
            let handle = self.compositor_thread.swap(ptr::null_mut(), Ordering::AcqRel);
            assert!(!handle.is_null());
            // SAFETY: the foreground owner consumes the join handle exactly once.
            assert_eq!(unsafe { pthread_join(handle, ptr::null_mut()) }, 0);
            assert!(self.compositor_stopped());
        } else {
            while !self.state(|s|s.poll_pending_output().expect("display retirement")) {
                crate::browser_smp::homes().current().unwrap().yield_now();
            }
        }
    }
    pub(crate) fn has_gpu(&self) -> bool { self.gpu.is_some() }
    pub(crate) fn with_gpu<T>(&self,run:impl FnOnce(&mut crate::browser_gpu::Backend)->T)->T {
        self.check();
        if crate::arch::runtime::host_mask_depth()!=0 || self.compositor.load(Ordering::Acquire)!=self.wake.current_id().unwrap_or_else(|_|self.die()).get() {self.die();}
        // SAFETY: only this dedicated task can enter; no callback reenters GPU
        // access, and no State/seat/IRQ lock is held across Mesa calls. Capture
        // destruction may enter the independent metadata registry.
        run(unsafe {&mut *self.gpu.as_ref().expect("GPU compositor").get()})
    }
    pub(crate) fn request_compositor_stop(&self) {
        self.assert_owner();
        crate::desktop_window::begin_shutdown();
        let _=self.compositor_stop.compare_exchange(0,1,Ordering::AcqRel,Ordering::Acquire);
        self.notify_compositor();
    }
    fn compositor_stopped(&self)->bool {
        self.compositor_stop.load(Ordering::Acquire)==2
    }
    fn retire_compositor(&self)->bool {
        if self.compositor_stopped() {return true;}
        let _ = crate::desktop_window::tick(self);
        if !crate::desktop_window::can_retire_gpu() {return false;}
        if let Some((index,..))=self.with_gpu(|gpu|gpu.poll()).unwrap_or_else(|_|self.die()) {
            self.state(|s|s.complete_gpu_frame(index,self.host.now_ns()).unwrap_or_else(|_|self.die()));
        }
        // Ordinary input progress deliberately does not wait for other outputs.
        // Terminal retirement must instead finish every submitted GPU frame.
        if !self.with_gpu(|gpu|gpu.retirement_ready()).unwrap_or_else(|_|self.die()) {return false;}
        if !self.state(|s|s.poll_pending_output().unwrap_or_else(|_|self.die())) {return false;}
        let (buffers,bytes)=self.with_gpu(|gpu|gpu.shutdown()).unwrap_or_else(|_|self.die());
        crate::browser_guest::native_failure(format_args!("gpu-compositor stopped buffers={buffers} bytes={bytes} pending=0"));
        crate::mesa_runtime::clear_stack();
        self.compositor_stop.store(2,Ordering::Release);
        true
    }
    pub(crate) fn application_time(&self)->u64 {self.host.now_ns()}
    pub(crate) fn import_window_image(&self,image:&crate::mesa_gpu::PublishedGpuImage)->Result<aluminos_scene::GpuImage,i32>{
        self.with_gpu(|gpu|unsafe{gpu.import_window_image(image)})
    }
    fn idle_deadline(&self, last_active: u64) -> Option<u64> {
        let (all_irq, input_ready, has_pending_input) = {
            let _mask = self.irq_mask();
            let mut input = self.inputs.lock();
            let pending = !input.pending.is_empty();
            let mut ready = input.leds != input.routing.lock_leds();
            for device in &mut input.devices {
                ready |= device.prepare_wait(true).unwrap_or_else(|_| self.die());
            }
            (
                !input.devices.is_empty() && input.devices.iter().all(|device| device.irq().is_some()),
                ready,
                pending,
            )
        };
        if input_ready {
            return None;
        }
        // Under exclusive fullscreen scanout, use a low-frequency 250 ms safety
        // deadline (well above C10's 3 ms residency threshold) so CPU 0 stays in
        // deep C10 while IPC/release/input/Resume can never suffer a lost wakeup.
        let now = self.host.now_ns();
        let deadline = if crate::desktop_window::scanout_exclusive()
            && all_irq
            && !has_pending_input
            && !crate::desktop_window::has_pending_updates()
        {
            Some(crate::derpl_bridge::bs_next_deadline(now, 0, 250_000_000))
        } else {
            let gpu_active = self.gpu.is_some()
                && self.with_gpu(|gpu| Ok::<_, i32>(gpu.is_active())).unwrap_or(false);

            let quiescent = last_active == 0 || now.saturating_sub(last_active) >= 2_000_000_000;
            use compositor_deadline::{Activity, Profile};
            let activity = if has_pending_input || gpu_active || crate::browser_gpu::screenshot_pending()
                || crate::desktop_window::has_pending_updates() {
                Activity::Busy
            } else if all_irq || (quiescent && {
                let _mask = self.irq_mask();
                self.inputs.lock().devices.is_empty()
            }) {
                Activity::Idle
            } else if quiescent {
                Activity::PollInput
            } else {
                Activity::Busy
            };
            let profile = match crate::system_power::power_profile() {
                crate::system_power::PROFILE_PERFORMANCE => Profile::Performance,
                crate::system_power::PROFILE_POWER_SAVER => Profile::PowerSaver,
                _ => Profile::Balanced,
            };
            let poll_ns = compositor_deadline::poll_interval(activity, profile);
            Some(crate::derpl_bridge::bs_next_deadline(now, 0, poll_ns))
        };
        deadline
    }

    fn poll_input(&self)->bool {
        self.assert_state_context();
        let mut gpu_progress=false;
        {gpu_progress|=crate::desktop_window::tick(self);}
        if self.gpu.is_some() && let Some((index,stamp,uploaded,textures,draws,verified,log))=self.with_gpu(|gpu|gpu.poll()).unwrap_or_else(|error| {
            crate::browser_guest::native_failure(format_args!("gpu-retirement failed error={error}"));self.die()
        }) {
            gpu_progress=true;
            self.state(|s|s.complete_gpu_frame(index,self.host.now_ns()).unwrap_or_else(|_|self.die()));
            if verified!=0 {crate::browser_guest::native_failure(format_args!("gpu-scanout shell=2 pixels={verified} verified=1"));}
            if log {
                if index==0 {crate::browser_guest::native_failure(format_args!("gpu-composition stamp={stamp} upload-bytes={uploaded} textures={textures} draws={draws} cpu-compose=0"));}
                else {crate::browser_guest::native_failure(format_args!("gpu-output-composition output={index} stamp={stamp} upload-bytes={uploaded} textures={textures} draws={draws} cpu-compose=0"));}
            }
        }
        // Retire any prior flip first. A busy output retains its request and
        // cannot be overwritten by a second caller while the mode is changing.
        let request = self.refresh_request.load(Ordering::Acquire);
        if request != 0 {
            let index = (request >> 32) as usize;
            let rate = request as u32;
            let result = self.with_gpu(|gpu| gpu.select_refresh(index, rate));
            if result != Ok(false) {
                if let Err(error) = result {
                    crate::browser_guest::native_failure(format_args!("refresh failed output={index} rate={rate} error={error}"));
                } else {
                    self.output_timing[index].1.store(u64::from(rate), Ordering::Release);
                }
                self.refresh_request.store(0, Ordering::Release);
                self.state(|s| s.shell_revision = s.shell_revision.checked_add(1).expect("shell revision"));
                gpu_progress = true;
            }
        }
        if self.has_gpu() { self.with_gpu(|gpu|gpu.service_display()); }
        let progressed;
        let ready=self.state(|s|s.poll_pending_output().unwrap_or_else(|_|self.die()));
        if ready && self.gpu.is_none() && crate::browser_gpu::screenshot_pending() {
            self.state(|s| s.capture_software_output());
        }
        let mut frames=if ready {let _mask=self.irq_mask();self.shell_frames.lock().take_ready()} else {Vec::new()};
        let schedule = {
            let _mask=self.irq_mask();
            let mut input=self.inputs.lock();
            let mode=self.state(|s| {
                let mode=s.poll_output(|bytes|self.ensure_heap(bytes)).unwrap_or_else(|_|self.die());
                if mode.is_some() {s.present_output(self.host).unwrap_or_else(|_|self.die());}
                crate::desktop_window::sync_session(s);
                (mode,s.output_suspended())
            });
            let (mode,suspended)=mode;
            if let Some(resizes)=mode {
                let NativeSeat{routing,pending,..}=&mut *input;
                if suspended {routing.suspend_output(pending);}
                else {routing.replace_output_commands(pending,resizes);}
            }
            // Keep draining physical reports while input delivery is BUSY. The
            // device ring is smaller than the owner queue; pausing device polls
            // here loses key/release reports during a burst.
            {
                let mut batches=crate::browser_input::Batches::default();
                INPUT_POLL_TICKS.fetch_add(1, Ordering::Relaxed);
                INPUT_DEVICES_COUNT.store(input.devices.len(), Ordering::Relaxed);
                INPUT_POLL_CPU.store(crate::arch::runtime::current_cpu_index().unwrap_or(usize::MAX), Ordering::Relaxed);
                INPUT_LAST_POLL_MS.store(self.host.now_ns() / 1_000_000, Ordering::Relaxed);
                for device in &mut input.devices {
                    batches.device_boundary();
                    device.poll(256,&mut batches).unwrap_or_else(|_|self.die());
                }
                if !batches.0.is_empty() {
                    let count: usize = batches.0.iter().map(|b| b.len()).sum();
                    INPUT_PHYS_EVENTS.fetch_add(count as u64, Ordering::Relaxed);
                }
                if let Some([modifiers, key]) = crate::remote_control::take_keypress() {
                    // A single request releases the key before releasing its modifiers,
                    // even if the remote connection disappears.
                    batches.device_boundary();
                    let mut keyboard = aluminos_usb::hid::Keyboard::default();
                    for report in [[modifiers, 0, key, 0, 0, 0, 0, 0], [modifiers, 0, 0, 0, 0, 0, 0, 0]] {
                        keyboard.report(&report, &mut batches).unwrap_or_else(|_| self.die());
                    }
                    keyboard.disconnect(&mut batches);
                }
                if let Some((x,y,action))=crate::remote_control::take_pointer() {
                    use aluminos_input::{Axis,Button,Event};
                    batches.0.push(alloc::vec![Event::Absolute{axis:Axis::X,position:x},Event::Absolute{axis:Axis::Y,position:y}]);
                    if action!=0 {
                        batches.0.push(alloc::vec![Event::Button{button:Button::Primary,pressed:action==1}]);
                    }
                }
                if !batches.0.is_empty() {
                    let now = self.host.now_ns();
                    crate::browser_smp::homes().boost_foreground(900, now.saturating_add(100_000_000));
                }
                crate::desktop_window::route_input(&mut batches.0);
                if !batches.0.is_empty() {
                    let input_start=batches.oldest_observation().unwrap_or_else(||self.host.now_ns());
                    if input.deferred_start.is_none() {
                        crate::ux_trace::record(input_start,1,0,0,batches.0.iter().map(|b|b.len()).sum::<usize>() as u64);
                        input.deferred_start=Some(input_start);
                    }

                    if crate::browser_diagnostics::verbose_diagnostics() {
                        for events in &batches.0 {
                            let stamp=self.host.now_ns();
                            if crate::browser_diagnostics::BrowserProfile::InputLatency.selected() {
                                crate::browser_guest::latency_record(format_args!("physical-input ns={stamp} events={events:?}"));
                            } else {
                                crate::application_runtime::record(format_args!("physical-input ns={stamp} events={events:?}"));
                            }
                        }
                    }
                }
                input.deferred_batches.append(&mut batches.0);
                let input_start=if ready {input.deferred_start.take()} else {None};
                if ready {batches.0=core::mem::take(&mut input.deferred_batches);}
                let NativeSeat {routing,pending,..}=&mut *input;
                progressed=ready && self.state(|s|self.composite_frame(s,
                    &mut frames,
                    |s| {
                        let now = self.host.now_ns();
                        let hover_due = s.desktop.workspace_hover_deadline().is_some_and(|at| at <= now);
                        let input_start = input_start.or_else(|| hover_due.then_some(now))?;
                        let mut redraw=false;
                        if suspended {
                            if crate::browser_diagnostics::verbose_diagnostics() {
                                let reports:usize=batches.0.iter().map(|b|b.len()).sum();
                                crate::browser_guest::native_failure(format_args!("output-suspended-drain reports={reports}"));
                            }
                        } else {
                            for events in &batches.0 {
                                redraw |= s.route_input(routing,events,pending).unwrap_or_else(|_|self.die());
                            }
                            redraw |= s.advance_workspace_hover(now, routing, pending).unwrap_or_else(|_|self.die());
                        }
                        crate::ux_trace::record(self.host.now_ns(),40,0,input_start,u64::from(redraw));
                        Some((input_start,redraw))
                    }));
            }
            let desired=input.routing.lock_leds();
            let changed=input.leds^desired;
            if changed!=0 {
                let mut retry=false;
                for device in &mut input.devices {
                    // Owners retain lock state even before a keyboard is hotplugged.
                    // Capability snapshots must not suppress that state update.
                    for (bit,led) in [(1,aluminos_input::Led::NumLock),(2,aluminos_input::Led::CapsLock),(4,aluminos_input::Led::ScrollLock)] {
                        if changed&bit==0 {continue;}
                        match device.set_led(led,desired&bit!=0) {
                            Ok(())|Err(aluminos_input::Error::Unsupported)=>{},
                            Err(aluminos_input::Error::Busy)=>retry=true,
                            Err(_)=>self.die(),
                        }
                    }
                }
                if !retry {input.leds=desired;}
            }
            let has_work=!input.pending.is_empty();
            input.delivery.reserve(has_work).then(||input.delivery.retry_delay_ms())
        };
        {
            let _mask=self.irq_mask();drop(frames);
            let retired=self.state(|s|self.shell_frames.lock().retire(|view|s.accepts_view(view)));
            drop(retired);
        }
        if self.gpu.is_some() && self.with_gpu(|gpu|gpu.can_compose()).unwrap_or_else(|_|self.die())
            && let Some((index,frame,expected,serial,rows))=self.state(|s|s.capture_gpu_frame(self.host).unwrap_or_else(|_|self.die())) {
            self.with_gpu(|gpu|gpu.submit(index,&frame,expected,serial,rows)).unwrap_or_else(|error|{
                crate::browser_guest::native_failure(format_args!("gpu-submit failed index={index} serial={serial} error={error}"));
                self.die()
            });
            drop(frame);
            gpu_progress=true;
        }
        if let Some(delay)=schedule {
            let task=BrowserTask {
                capture:core::ptr::from_ref(self.immortal()).cast_mut().cast(),
                run:Some(Self::deliver_input),destroy:Some(Self::retire_input),
            };
            // SAFETY: the capture is this immortal authenticated owner. The
            // reserved delivery is exclusive until destroy; both callbacks are
            // image-lifetime, owner-only and nonthrowing. No mask/borrow spans
            // adoption. Only BUSY retries are delayed; fresh input joins the
            // ordinary ready queue and still obeys its bounded dispatch fairness.
            unsafe {
                if delay==0 || !self.wake.is_owner().unwrap_or_else(|_|self.die()) {self.runtime.get().enqueue(task);}
                else {self.runtime.get().enqueue_after(delay,task);}
            }
        }
        {return progressed || gpu_progress;}
    }
    extern "C" fn deliver_input(capture:*mut core::ffi::c_void) {
        // SAFETY: only poll_input supplies this immortal BrowserOwner pointer;
        // Runtime executes the callback on its authenticated owner after all
        // queue borrows and masks end. Nested polling keeps delivery reserved.
        let owner=unsafe {&*capture.cast::<Self>()};
        owner.service_input();
    }
    extern "C" fn retire_input(capture:*mut core::ffi::c_void) {
        // SAFETY: same immortal capture as deliver_input. Runtime calls destroy
        // exactly once, after run returns or when discarding the queued task.
        let owner=unsafe {&*capture.cast::<Self>()};
        owner.assert_owner();
        let has_more = {
            let _mask=owner.irq_mask();
            let mut input = owner.inputs.lock();
            if !input.delivery.retire() {owner.die();}
            !input.pending.is_empty()
        };
        if has_more {
            owner.notify_compositor();
        }
    }
    fn dispatch_input(&self,command:crate::browser_input::Command)->Result<crate::browser_input::Dispatch,u32> {
        use crate::browser_input::Dispatch;
        // Once system shutdown starts, drain physical releases without
        // entering clients whose producers are already being joined.
        if crate::browser_guest::shutdown_requested() {return Ok(Dispatch::Rejected(2));}
        if crate::browser_input::requests_usb_write_watch(command) {
            let _mask=self.irq_mask();for device in &mut self.inputs.lock().devices {device.storage_write_watch();}
            return Ok(Dispatch::Completed);
        }
        if crate::browser_input::requests_usb_timeout_probe(command) {
            let _mask=self.irq_mask();for device in &mut self.inputs.lock().devices {device.storage_timeout_probe();}
            return Ok(Dispatch::Completed);
        }
        if crate::browser_input::requests_usb_reconnect(command) {
            let _mask=self.irq_mask();for device in &mut self.inputs.lock().devices {device.storage_reconnect();}
            return Ok(Dispatch::Completed);
        }
        if crate::browser_input::requests_usb_watch(command) {
            let _mask=self.irq_mask();for device in &mut self.inputs.lock().devices {device.storage_watch();}
            return Ok(Dispatch::Completed);
        }
        if crate::browser_input::requests_usb_diagnostic(command) {
            {self.start_usb_consumer();}
            return Ok(Dispatch::Completed);
        }
        if crate::browser_input::requests_shutdown(command) {
            crate::browser_guest::request_shutdown();
            return Ok(Dispatch::Completed);
        }
        if let Some(result)=crate::shell_native::dispatch(self,command) {return result;}
        Ok(Dispatch::Rejected(2))
    }
    fn service_input(&self) {
        self.assert_owner();
        // No NativeSeat/State/Host borrow or mask spans a foreign call. The
        // delivery stays reserved through all calls, preventing nested reentry.
        let result=crate::browser_input::drain_commands(
            || {let _mask=self.irq_mask();self.inputs.lock().pending.front().copied()},
            |command| {
                let result=self.dispatch_input(command);
                if let Ok(outcome)=result {
                    let _mask=self.irq_mask();
                    if !self.inputs.lock().delivery.observe(outcome) {self.die();}
                }
                if crate::browser_diagnostics::verbose_diagnostics() && !matches!(result,Ok(crate::browser_input::Dispatch::Busy)) {
                    crate::application_runtime::record(format_args!("input-dispatch command={command:?} result={result:?}"));
                }
                result
            },
            |result| {
                {let _mask=self.irq_mask();self.inputs.lock().pending.pop_front();}
                if let crate::browser_input::Dispatch::Rejected(status)=result {
                    crate::browser_guest::native_failure(format_args!("input rejected status={status}"));
                }
            },
        );
        if let Err(status)=result {
            crate::browser_guest::native_failure(format_args!("input status={status}"));self.die()
        }
    }
    pub(crate) fn refresh_choices(&self,index:usize)->&[u32] {
        self.output_timing.get(index).map_or(&[],|(_,_,rates)|rates.as_slice())
    }
    pub(crate) fn request_refresh(&self,index:usize,rate:u32)->bool {
        self.assert_owner();
        if !self.refresh_choices(index).contains(&rate) {return false;}
        if self.refresh_request.load(Ordering::Acquire) != 0 {return false;}
        if self.output_timing[index].1.load(Ordering::Acquire)==u64::from(rate) {return true;}
        let request=((index as u64)<<32)|u64::from(rate);
        if self.refresh_request.compare_exchange(0,request,Ordering::AcqRel,Ordering::Acquire).is_err() {return false;}
        self.notify_compositor();
        true
    }
    pub(crate) fn output_timing(&self,index:usize)->Option<(u64,u32)> {
        self.assert_owner();
        self.output_timing.get(index).map(|(id,rate,_)|(*id,rate.load(Ordering::Acquire) as u32))
    }
    pub(crate) fn state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        self.assert_state_context();
        let _mask = self.irq_mask();
        self.state.with(f)
    }
    pub(crate) fn start_http_service(&self) {
        self.assert_owner();
        let http=self.state(|state| state.http_channel());
        http.start().unwrap_or_else(|_|self.die());
    }
    pub(crate) fn start_usb_services(&'static self) {
        self.assert_owner();
        struct Wake(&'static BrowserOwner);
        impl crate::usb_storage::RequestWake for Wake {fn request(&self){self.0.notify_input();}}
        // Before application entry/compositor startup: local Task preserves PCI
        // affinity, while subsequent input consumers receive only proxy queues.
        let _mask=self.irq_mask();
        let wake:alloc::sync::Arc<dyn crate::usb_storage::RequestWake>=alloc::sync::Arc::new(Wake(self));
        let mut input=self.inputs.lock();
        for device in core::mem::take(&mut input.devices) {
            if let crate::input_device::NativeInput::Usb(device)=device {
                let (proxy,running)=crate::usb_service::start(device,self.frames,Some(wake.clone())).unwrap_or_else(|_|self.die());
                input.devices.push(crate::input_device::NativeInput::UsbService(proxy));self.usb_services.lock().push(running);
            }else{input.devices.push(device);}
        }
        crate::application_runtime::record(format_args!("USB owners registered count={}",self.usb_services.lock().len()));
    }
    fn start_usb_consumer(&self) {
        self.assert_owner();
        {let _mask=self.irq_mask();let mut state=self.usb_consumer.lock();if state.0{return;}state.0=true;}
        struct Wake(&'static OwnerRuntime);
        impl crate::usb_storage::RequestWake for Wake {fn request(&self){self.0.notify_source();}}
        let wake={let _mask=self.irq_mask();alloc::sync::Arc::new(Wake(self.runtime.get()))};
        match crate::usb_storage_probe::Probe::start(wake) {
            Ok(probe)=>{let _mask=self.irq_mask();self.usb_consumer.lock().1=Some(probe);},
            Err(e)=>{crate::application_runtime::record(format_args!("USB storage diagnostic result=FAIL consumer-start={e:?}"));},
        }
    }
    pub(crate) fn finish_usb_consumer(&self,cancel:bool) {
        self.assert_owner();
        let probe={let _mask=self.irq_mask();let mut state=self.usb_consumer.lock();
            if state.1.as_ref().is_some_and(|p|cancel || p.done()){state.1.take()}else{None}};
        let Some(probe)=probe else{return;};
        if cancel {probe.cancel();}
        // No seat lock or local mask may span pthread_join.
        let result=probe.join();
        let _mask=self.irq_mask();
        match result {
            Ok(mut clients)=>{
                if !cancel {
                    let mut failure = None;
                    for device in &mut self.inputs.lock().devices {
                        if let Err(error) = device.storage_consumer_finished(&mut clients) {
                            failure = Some(error);
                        }
                    }
                    if let Some(error) = failure {
                        crate::application_runtime::record(format_args!("USB storage diagnostic result=FAIL handoff={error:?}"));
                    }
                }
                drop(clients);
            },
            Err(e) if !cancel=>{crate::application_runtime::record(format_args!("USB storage diagnostic result=FAIL consumer={e:?}"));},
            Err(_)=>{},
        }
    }
    // The USB controller can also own the root disk. Keep it running until
    // filesystem clients have closed and the ext4 owner has drained its writes.
    pub(crate) fn stop_usb_services(&self) {
        self.assert_owner();
        {
            loop {
                let running={let _mask=self.irq_mask();self.usb_services.lock().pop()};
                let Some(running)=running else{break;};running.stop().unwrap_or_else(|_|self.die());
            }
        }
    }
    pub(crate) fn shutdown_input(&self) {
        self.assert_owner();
        let _mask=self.irq_mask();
        for device in &mut self.inputs.lock().devices {device.shutdown().unwrap_or_else(|_|self.die());}
    }
    /// Stop producers before quit; cancellation events become queued owner tasks.
    /// Pump/drain captures before releasing C++ dependencies (owner is immortal).
    pub fn shutdown(&self) {
        self.finish_usb_consumer(true);
        crate::browser_smp::detach_input();
        self.state(|s| s.shutdown());
    }
}
unsafe impl NativeServices for BrowserOwner {
    fn idle_trace(&self) -> bool { crate::browser_diagnostics::BrowserProfile::IdleCounters.selected() }
    fn observe(&self, event: aluminos_executor::Observation) {
        crate::browser_idle::COUNTERS.observe(event);
    }
    fn should_yield(&self) -> bool {
        self.foreground_wake.swap(false, Ordering::AcqRel) || crate::browser_guest::shutdown_requested()
            || self.host.now_ns() >= self.next_tick.load(Ordering::Relaxed)
    }
    type Mask<'a> = IrqMask<'a>;
    fn mask(&self) -> Self::Mask<'_> {
        self.irq_mask()
    }
    fn is_current_context(&self) -> bool {
        (self.hooks.context)()
    }
    fn is_owner_thread(&self) -> bool {
        self.check();
        self.wake.is_owner().unwrap_or_else(|_|self.die())
    }
    fn now_ms(&self) -> u64 {
        self.check();
        self.host.now_ns() / 1_000_000
    }
    fn now_ns(&self) -> u64 {
        self.check();
        self.host.now_ns()
    }
    fn poll(&self) {
        crate::desktop_window::sync_clipboard(self);
        self.finish_usb_consumer(false);
        let started=self.host.now_ns();
        self.state(|s|s.http_channel()).drain();
        let network_done=self.host.now_ns();
        // Only the device-backed compositor moves input service off this
        // owner. A CPU-rendered shell still drains its physical input here.
        if self.gpu.is_none() {self.poll_input();}
        {
            static COUNT: AtomicU64=AtomicU64::new(0);
            static NETWORK: AtomicU64=AtomicU64::new(0);
            static INPUT: AtomicU64=AtomicU64::new(0);
            let now=self.host.now_ns();
            let network=NETWORK.fetch_add(network_done.saturating_sub(started),Ordering::Relaxed)+network_done.saturating_sub(started);
            let input=INPUT.fetch_add(now.saturating_sub(network_done),Ordering::Relaxed)+now.saturating_sub(network_done);
            let count=COUNT.fetch_add(1,Ordering::Relaxed)+1;
            if crate::browser_diagnostics::verbose_diagnostics() && count%4096==0 { crate::browser_guest::native_failure(format_args!("service-poll count={count} network-total-ns={network} input-total-ns={input}")); }
        }
        if self.idle_trace() {
            use crate::browser_idle_counters::Counter;
            crate::browser_idle::COUNTERS.add(Counter::Poll,1);
            crate::browser_idle::COUNTERS.add(Counter::PollNs,self.host.now_ns().saturating_sub(started));
        }
    }
    fn wait(&self, epoch: &AtomicU64, observed: u64, deadline_ms: Option<u64>) {
        self.wait_ns(epoch,observed,deadline_ms.map(|ms|ms.checked_mul(1_000_000).unwrap_or_else(||self.die())));
    }
    fn wait_ns(&self, epoch: &AtomicU64, observed: u64, deadline_ns: Option<u64>) {
        self.assert_owner();
        let (interrupt_input,input_ready)=if self.gpu.is_some() {
            // The dedicated GPU compositor owns and drains physical input devices.
            (true, false)
        } else {
            let _mask=self.irq_mask();
            let mut input=self.inputs.lock();
            let arm=input.pending.is_empty();
            // A busy output queue must not park the owner before pending LED
            // changes have another chance to reclaim/submit status buffers.
            let mut ready=input.leds!=input.routing.lock_leds();
            for device in &mut input.devices {
                ready |= device.prepare_wait(arm).unwrap_or_else(|_|self.die());
            }
            // Arm/recheck closes the queue completion race; the notifier and
            // WaitDomain close the remote observation/owner registration race.
            if ready {(false,true)} else {(input.devices.iter().all(|device|device.irq().is_some()),false)}
        };
        if input_ready {
            if self.idle_trace() { crate::browser_idle::COUNTERS.add(crate::browser_idle_counters::Counter::InputReady,1); }
            return;
        }
        let tick = self.next_tick.load(Ordering::Relaxed);
        let deadline_ns = Some(deadline_ns.unwrap_or(tick).min(tick));
        let deadline=if interrupt_input {deadline_ns} else {
            let poll=self.host.now_ns().checked_add(10_000_000).unwrap_or_else(||self.die());
            Some(deadline_ns.unwrap_or(poll).min(poll))
        };
        // The shared native adapter arbitrates compare/registration with remote
        // wake under WaitDomain exclusion; no service borrow spans the switch.
        let wait_start = self.host.now_ns();
        if self.idle_trace() { crate::browser_idle::COUNTERS.wait_enter(wait_start,deadline); }
        let previous = crate::application_runtime::foreground_wait_begin();
        let _outcome=self.wake.wait(epoch,observed,deadline).unwrap_or_else(|_|self.die());
        crate::application_runtime::foreground_wait_end(previous, self.host.now_ns().saturating_sub(wait_start));
        if self.idle_trace() {
            use crate::browser_idle_counters::Outcome;
            let outcome=match _outcome {aluminos_scheduler::WaitResult::Changed=>Outcome::Changed,aluminos_scheduler::WaitResult::Woken=>Outcome::Woken,aluminos_scheduler::WaitResult::TimedOut=>Outcome::TimedOut};
            crate::browser_idle::COUNTERS.wait_return(wait_start,self.host.now_ns(),outcome);
        }
    }
    fn notify(&self) {
        self.check();
        let _awoken=self.wake.notify().unwrap_or_else(|_|self.die());
        if self.idle_trace() {
            use crate::browser_idle_counters::Counter;
            crate::browser_idle::COUNTERS.add(Counter::Notify,1);
            crate::browser_idle::COUNTERS.add(Counter::Awoken,_awoken as u64);
        }
    }
    #[track_caller]
    fn fatal(&self) -> ! {
        self.die()
    }
}

static SERVICES:spin::Once<&'static BrowserOwner> = spin::Once::new();
pub(crate) fn shell_owner()->&'static BrowserOwner { SERVICES.get().copied().expect("desktop owner") }
pub fn aluminos_shell_frame_v1_capture(view:u64,width:u32,height:u32)->u64 {
    let owner=shell_owner();owner.assert_owner();let _mask=owner.irq_mask();
    let (configure,regions)=owner.state(|s| {
        if s.decoration_views.contains_key(&view) {s.decoration_regions.get(&view).cloned().unwrap_or((u64::MAX,Vec::new()))}
        else {(s.desktop.popup_capture_configure(view).unwrap_or_else(||s.applied_configure(view)),Vec::new())}
    });
    owner.shell_frames.lock().capture_regions(view,configure,(width,height),regions)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_frame_v1_release(id:u64) {
    let owner=shell_owner();owner.check();let _mask=owner.irq_mask();owner.shell_frames.lock().release(id);
}
fn aluminos_compositor_v1_enter() {
    let owner=shell_owner();owner.check();
    let id=owner.wake.current_id().unwrap_or_else(|_|owner.die()).get();
    if owner.wake.is_owner().unwrap_or_else(|_|owner.die())
        || owner.compositor.compare_exchange(0,id,Ordering::AcqRel,Ordering::Acquire).is_err() {owner.die();}
    crate::ux_trace::PAINT_TASK.select(id).unwrap_or_else(|_|owner.die());
    let _mask=owner.irq_mask();
    owner.compositor_wait.call_once(||owner.wake.for_current().unwrap_or_else(|_|owner.die()));
    drop(_mask);
    {
        crate::browser_guest::mesa_compiler_enter();
        let driver=owner.with_gpu(|gpu|gpu.start()).unwrap_or_else(|error|{crate::browser_guest::native_failure(format_args!("gpu-compositor-create error={error}"));owner.die()});
        crate::browser_guest::native_failure(format_args!("gpu-compositor backend={driver} owner=dedicated native-locks=none"));
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_compositor_v1_tick()->u32 {
    let owner=shell_owner();owner.check();
    if owner.compositor.load(Ordering::Acquire)!=owner.wake.current_id().unwrap_or_else(|_|owner.die()).get() {owner.die();}
    // Observe before polling: a producer publishing between the empty poll
    // and wait registration invalidates the epoch predicate under WaitDomain.
    let observed=owner.compositor_epoch.load(Ordering::Acquire);
    if owner.compositor_stop.load(Ordering::Acquire)!=0 {
        if owner.retire_compositor() {return 2;}
        // Renderer services must already be stopped here; only GPU retirement
        // is polled. A stale expired renderer timer must not cause busy waiting.
        let deadline=compositor_deadline::next(owner.host.now_ns(),0).unwrap_or_else(||owner.die());
        owner.compositor_wait.get().unwrap_or_else(||owner.die())
            .wait(&owner.compositor_epoch,observed,Some(deadline)).unwrap_or_else(|_|owner.die());
        return 1;
    }
    static LAST_COMPOSITOR_ACTIVITY_NS: AtomicU64 = AtomicU64::new(0);
    if owner.poll_input() {
        LAST_COMPOSITOR_ACTIVITY_NS.store(owner.host.now_ns(), Ordering::Relaxed);
    } else {
        let Some(deadline) = owner.idle_deadline(LAST_COMPOSITOR_ACTIVITY_NS.load(Ordering::Relaxed)) else {
            LAST_COMPOSITOR_ACTIVITY_NS.store(owner.host.now_ns(), Ordering::Relaxed);
            return 1;
        };
        owner.compositor_wait.get().unwrap_or_else(||owner.die())
            .wait(&owner.compositor_epoch,observed,Some(deadline)).unwrap_or_else(|_|owner.die());
    }
    // Nonzero means this tick already handled progress or idle waiting; the
    // existing native ABI must not add a second userspace sleep afterwards.
    1
}
/// # Safety
/// The raster worker lends a completed BGRA premultiplied CPU surface, with
/// stride*height readable bytes, until this synchronous copy returns. No C++
/// object or borrowed pixel address escapes into the compositor's queue.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_compositor_v1_pixels(capture:u64,revision:u64,pixels:*const u8,width:u32,height:u32,stride:usize) {
    let owner=shell_owner();owner.check();
    let _mask=owner.irq_mask();
    let capture=owner.shell_frames.lock().get(capture).unwrap_or_else(||owner.die());
    // Backing stores include resize slack. Only the captured viewport can be
    // published, so never transfer or retain the off-window allocation padding.
    let (visible_width,visible_height)=capture.viewport;
    if visible_width==0 || visible_height==0 || visible_width>width || visible_height>height {return;}
    let (width,height)=(visible_width,visible_height);
    let bytes=(width as usize).checked_mul(height as usize).and_then(|n|n.checked_mul(4)).unwrap_or_else(||owner.die());
    owner.ensure_heap(bytes).unwrap_or_else(|_|owner.die());
    let len=stride.checked_mul(height as usize).filter(|n|*n<=isize::MAX as usize).expect("raster length");
    assert!(!pixels.is_null() && stride>=width as usize*4);
    // SAFETY: DerpL holds the complete pixel buffer for this synchronous copy.
    let src=unsafe {core::slice::from_raw_parts(pixels,len)};
    let image=aluminos_scene::Frame::copy_rows(width,height,stride,
        aluminos_scene::PixelFormat::Bgra8Premultiplied,src)
        .and_then(|frame|frame.freeze()).expect("desktop raster");
    let displaced=owner.shell_frames.lock().publish(shell_frames::Ready{capture,image,revision});
    drop(displaced);
    owner.notify_compositor();
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_notify() {shell_owner().notify_compositor();}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_gpu_v1_context(out:*mut core::ffi::c_void)->u32 {
    let owner=shell_owner();
    u32::from(owner.with_gpu(|gpu|unsafe {gpu.skia_context(out)}).is_ok())
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_available()->bool { shell_owner().gpu.is_some() }
