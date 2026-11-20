//! Real cooperative browser owner. Immortal, once-activated, fixed owner task.
use crate::{
    acpi_host::BootstrapHost,
    browser_services::{Callbacks, Inputs, State},
    thread_runtime::ClockIrq,
};
use alloc::{boxed::Box, collections::VecDeque, vec::Vec};
use aluminos_input::InputSource;
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_executor::{Activation, Task as BrowserTask, NativeServices, Runtime};
use aluminos_browser_services::{Frame, Request, Services};
use aluminos_scheduler::{Scheduler, ThreadId, home::Access};
use crate::executor_wake::ExecutorWake;
use core::{
    cell::RefCell,
    sync::atomic::{AtomicU64, Ordering},
};
#[cfg(feature="test-browser-shell")]
#[path="compositor_deadline.rs"]
mod compositor_deadline;

pub type NativeScheduler = Scheduler<'static, ClockIrq<'static>>;
pub const QUEUE_CAPACITY: usize = 1024;
pub type OwnerRuntime = Runtime<BrowserOwner, QUEUE_CAPACITY>;
#[cfg(feature="test-browser-shell")]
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
    host: &'static BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    wake: ExecutorWake,
    hooks: Hooks,
    state: spin::Mutex<State>,
    #[cfg(feature="test-browser-mesa")] gpu:Option<core::cell::UnsafeCell<crate::browser_gpu::Backend>>,
    // Snapshot before moving the device to its exclusive compositor owner.
    #[cfg(feature="test-browser-mesa")] display_irq:Option<(usize,aluminos_platform::IrqSource)>,
    #[cfg(feature="test-browser-mesa")] refresh_request:AtomicU64,
    #[cfg(feature="test-browser-mesa")] output_timing:Vec<(u64,AtomicU64,Vec<u32>)>,
    // 0 running, 1 stop requested, 2 resources reclaimed. Only the compositor
    // writes completion, after retiring the last submitted frame.
    #[cfg(feature="test-browser-mesa")] compositor_stop:AtomicU64,
    surfaces: crate::native_surfaces::Registry<ThreadId>,
    callbacks: Callbacks,
    interaction: RefCell<aluminos_interaction::Interaction>,
    inputs: spin::Mutex<NativeSeat>,
    #[cfg(feature="native-smp")]
    usb_consumer:spin::Mutex<(bool,Option<crate::usb_storage_probe::Probe>)>,
    #[cfg(feature="native-smp")]
    usb_services:spin::Mutex<Vec<crate::usb_service::Running>>,
    runtime: Activation<BrowserOwner, QUEUE_CAPACITY>,
    identity: aluminos_browser_services::Activation<BrowserOwner>,
    #[cfg(feature="test-browser-shell")]
    shell_frames:spin::Mutex<shell_frames::Frames>,
    #[cfg(feature="test-browser-shell")]
    shell_frame:AtomicU64,
    #[cfg(feature="test-browser-shell")]
    compositor:AtomicU64,
    #[cfg(feature="test-browser-shell")]
    compositor_epoch:AtomicU64,
    #[cfg(feature="test-browser-shell")]
    compositor_deadline:AtomicU64,
    #[cfg(feature="test-browser-shell")]
    compositor_wait:spin::Once<ExecutorWake>,
}
struct NativeSeat {
    devices: alloc::vec::Vec<crate::input_device::NativeInput>,
    routing: crate::browser_input::Seat,
    leds:u8,
    pending: VecDeque<crate::browser_input::Command>,
    delivery: crate::browser_input::Delivery,
    deferred_batches:Vec<Vec<aluminos_input::Event>>,
    deferred_start:Option<u64>,
    #[cfg(feature="test-browser-shell")] editor_snapshot:Option<(u64,u64,u64,u32,u32,u32,u32)>,
}
// SAFETY: constructor authenticates fixed foreground homes. The interaction
// RefCell remains engine-only. State and seat are shared with the authenticated
// compositor under IRQ-masked mutexes; neither lock spans foreign execution.
// ExecutorWake resolves only the calling CPU's scheduler, never a remote Core.
unsafe impl Sync for BrowserOwner {}
impl BrowserOwner {
    #[cfg(feature="test-browser-shell")]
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
    #[cfg(feature="test-browser-shell")]
    fn shell_submission(&self)->Option<alloc::sync::Arc<shell_frames::Capture>> {
        #[cfg(feature="test-browser-shell")]
        {
            self.assert_owner();let id=self.shell_frame.load(Ordering::Relaxed);
            let _mask=self.irq_mask();self.shell_frames.lock().get(id)
        }
    }
    /// # Safety
    /// Host/Frames/scheduler/device/network/window must be the real admitted resources.
    /// Frames and their unchanged Normal WB RW/NX mappings remain retained.
    /// Called on the registered running engine task (never dispatcher); owner is
    /// its authentic Thread::id. Context hook proves admitted fixed foreground homes, outside
    /// IRQ/panic and without migration. Local remains sole-CPU; Homes must
    /// authenticate every producer. All RefCell/device services remain owner-only. Hooks cannot allocate, yield or reenter.
    /// Authenticate route, roots, wall time and entropy before transfer. Callback
    /// addresses are authentic image-lifetime nonthrowing C++ entry points.
    /// Leak/pin this owner forever before activation; no unwinding/foreign exit
    /// across service calls. Dispatcher drives Host timers and Scheduler::run.
    pub unsafe fn new(
        host: &'static BootstrapHost,
        frames: &'static crate::frame_owner::Frames,
        scheduler: impl Into<Access<ClockIrq<'static>>>,
        owner: ThreadId,
        hooks: Hooks,
        devices: alloc::vec::Vec<crate::input_device::NativeInput>,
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
        if inputs.route.server_name != "aluminos.test"
            || inputs.route.authority != b"aluminos.test"
            || inputs.route.endpoint.address != crate::board::network::endpoint().address
            || inputs.route.endpoint.port != crate::board::network::endpoint().port
            || inputs.roots.is_empty()
            || inputs.view_id == 0
        {
            (hooks.fatal)()
        }
        let wake = ExecutorWake::new(scheduler,owner).unwrap_or_else(|_| (hooks.fatal)());
        let callbacks = inputs.callbacks;
        let runtime = Activation::new(hooks.fatal);
        let identity = aluminos_browser_services::Activation::new(hooks.fatal);
        #[cfg(feature="test-browser-mesa")]
        let output_timing = inputs.gpu.as_ref().map(|device| {
            (0..device.output_count()).map(|index| {
                let (display,head,mode)=device.output_mode(index).unwrap_or_else(|_|(hooks.fatal)());
                let rate=mode.refresh_millihz().filter(|rate|*rate!=0).unwrap_or_else(||(hooks.fatal)());
                ((u64::from(display)<<32)|u64::from(head),AtomicU64::new(u64::from(rate)),device.refresh_choices(index))
            }).collect()
        }).unwrap_or_default();
        #[cfg(feature="test-browser-mesa")]
        let display_irq=match inputs.gpu.as_ref() {
            Some(crate::browser_gpu::Device::Nvidia(device))=>aluminos_display::Display::wake_source(&**device),
            Some(crate::browser_gpu::Device::Intel(..))=>None,
            None=>inputs.display.wake_source(),
        };
        #[cfg(feature="test-browser-mesa")]
        let gpu=inputs.gpu.take().map(|d|core::cell::UnsafeCell::new(crate::browser_gpu::Backend::new(d,host)));
        let state=State::new(inputs).unwrap_or_else(|_|(hooks.fatal)());
        let result = Self {
            host,
            frames,
            wake,
            hooks,
            state: spin::Mutex::new(state),
            #[cfg(feature="test-browser-mesa")] gpu,
            #[cfg(feature="test-browser-mesa")] display_irq,
            #[cfg(feature="test-browser-mesa")] output_timing,
            #[cfg(feature="test-browser-mesa")] refresh_request:AtomicU64::new(0),
            #[cfg(feature="test-browser-mesa")] compositor_stop:AtomicU64::new(0),
            surfaces: crate::native_surfaces::Registry::new(),
            callbacks,
            #[cfg(feature="native-smp")]
            usb_consumer:spin::Mutex::new((false,None)),
            #[cfg(feature="native-smp")]
            usb_services:spin::Mutex::new(Vec::new()),
            runtime,
            identity,
            #[cfg(feature="test-browser-shell")]
            shell_frames:spin::Mutex::new(shell_frames::Frames::new()),
            #[cfg(feature="test-browser-shell")]
            shell_frame:AtomicU64::new(0),
            #[cfg(feature="test-browser-shell")]
            compositor:AtomicU64::new(0),
            #[cfg(feature="test-browser-shell")]
            compositor_epoch:AtomicU64::new(0),
            #[cfg(feature="test-browser-shell")]
            compositor_deadline:AtomicU64::new(0),
            #[cfg(feature="test-browser-shell")]
            compositor_wait:spin::Once::new(),
            interaction:RefCell::new(aluminos_interaction::Interaction::new()),
            inputs:spin::Mutex::new(NativeSeat {devices,routing:crate::browser_input::Seat::new(),leds:0,pending:VecDeque::new(),delivery:crate::browser_input::Delivery::default(),deferred_batches:Vec::new(),deferred_start:None,#[cfg(feature="test-browser-shell")] editor_snapshot:None}),
        };
        drop(mask);
        result
    }
    #[cfg(feature="test-smp-browser-owner")]
    pub(crate) fn probe_runtime(&self)->&'static OwnerRuntime{self.runtime.get()}
    #[cfg(feature="test-smp-http-stress")]
    pub(crate) fn probe_http_retirement(&self) -> (usize, usize, bool, bool) {
        self.state(|s| s.probe_http_retirement())
    }
    #[track_caller]
    pub fn die(&self) -> ! {
        crate::boot_journal::record_reason(format_args!("browser-owner"));
        crate::browser_guest::native_failure(format_args!("owner-failure at={}", core::panic::Location::caller()));
        (self.hooks.fatal)()
    }
    #[track_caller]
    fn check(&self) {
        if !(self.hooks.context)() {
            self.die()
        }
    }
    /// Borrow the persistent composition on its engine owner under the Host mask.
    /// The closure must not call foreign code, pump, yield or unwind. Queue owned
    /// work only after this borrow ends; no second Desktop or Registry is created.
    pub(crate) fn with_desktop_registry<R>(&self,f:impl FnOnce(&mut aluminos_desktop::Desktop,&mut aluminos_desktop::shell::Registry)->R)->R {
        self.assert_owner();self.state(|s|{
            let result=f(&mut s.desktop,&mut s.window_registry);
            #[cfg(feature="test-browser-shell")]
            s.retire_configures();
            result
        })
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn shell_resize_view(&self,window:aluminos_desktop::WindowId,generation:u64,width:u32,height:u32) {
        let _mask=self.irq_mask();self.inputs.lock().pending.push_back(crate::browser_input::Command::ViewResize{window,generation,width,height});
    }
    /// Notify after a native Desktop/Registry mutation. Call only after the
    /// composition closure ends; no foreign callback is made under its borrow.
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn composition_changed(&self) {
        self.assert_owner();
        let (focused,primary,surfaces)=self.state(|s|{
            s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision");
            s.render();s.present_output(&self.surfaces,self.host).unwrap_or_else(|_|self.die());
            (s.desktop.focused(),s.browser_window(),s.decoration_views.keys().copied().chain(s.desktop.popup_views()).collect::<alloc::vec::Vec<_>>())
        });
        let _mask=self.irq_mask();let mut input=self.inputs.lock();
        let NativeSeat{routing,pending,..}=&mut *input;
        routing.retain_surfaces(&surfaces,pending);
        routing.composition_focus(focused,primary,pending);
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn shell_focus_view(&self,window:aluminos_desktop::WindowId) {
        let primary=self.state(|s|s.browser_window());
        let _mask=self.irq_mask();let mut input=self.inputs.lock();
        let NativeSeat{routing,pending,..}=&mut *input;
        routing.focus_view(Some(window),primary,pending);
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn attach_shell(&self,view:u64) {
        self.assert_owner();
        let resize=self.state(|s|s.attach_shell(view,&self.surfaces).unwrap_or_else(|_|self.die()));
        let primary=self.state(|s|s.browser_window());
        let _mask=self.irq_mask();let mut input=self.inputs.lock();
        let NativeSeat{routing,pending,..}=&mut *input;
        routing.enable_shell();routing.focus_view(Some(primary),primary,pending);pending.push_back(resize);
    }
    pub fn assert_owner(&self) {
        self.check();
        if !self.wake.is_owner().unwrap_or_else(|_|self.die()) {
            self.die()
        }
    }
    fn assert_state_context(&self) {
        self.check();
        #[cfg(feature="test-browser-shell")]
        if self.compositor.load(Ordering::Acquire)==self.wake.current_id().unwrap_or_else(|_|self.die()).get() {return;}
        self.assert_owner();
    }
    /// Adopt producer pixels and route the same tick's input before one render.
    /// The caller owns State and the input queue; acknowledgements follow the
    /// shared presentation, never the intermediate producer-only desktop.
    fn composite_frame(&self,s:&mut State,
        #[cfg(feature="test-browser-shell")] frames:&mut Vec<shell_frames::Ready>,
        input:impl FnOnce(&mut State)->Option<(u64,bool)>)->bool {
        #[cfg(feature="test-browser-shell")]
        let mut published=Vec::with_capacity(frames.len());
        #[cfg(not(feature="test-browser-shell"))]
        let published:Vec<(u64,u64)>=Vec::new();
        #[cfg(feature="test-browser-shell")]
        while let Some(ready)=frames.pop() {
            let view=ready.capture.view;
            let revision=ready.revision;
            if !s.accepts_view(view) {continue;}
            if !s.adopt_image(view,ready.image,Some(ready.capture)).unwrap_or_else(|_|{crate::browser_guest::native_failure(format_args!("compositor-publication view={view}"));self.die()}) {continue;}
            published.push((view,revision));
        }
        let input=input(s);
        let redraw=input.is_some_and(|(_,redraw)|redraw);
        let progressed=!published.is_empty() || input.is_some();
        if !published.is_empty() || redraw {
            s.render();
            if let Some((start,true))=input {crate::ux_trace::record(self.host.now_ns(),41,0,start,0);}
            s.queue_output(&self.surfaces,self.host,crate::browser_services::FrameSignals {publications:published,inputs:input.into_iter().collect()}).unwrap_or_else(|_|self.die());
        } else if let Some((start,redraw))=input {
            crate::ux_trace::record(self.host.now_ns(),42,0,start,u64::from(redraw));
        }
        progressed
    }
    pub fn irq_mask(&self) -> IrqMask<'_> {
        self.check();
        IrqMask {
            host: self.host,
            saved: Some(self.host.disable_interrupts()),
        }
    }
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn notify_http(&self) { self.runtime.get().notify_source(); }
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn notify_input(&self) {
        self.runtime.get().notify_source();
        #[cfg(feature="test-browser-shell")]
        self.notify_compositor();
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn display_wake_source(&self)->Option<(usize,aluminos_platform::IrqSource)> {
        #[cfg(feature="test-browser-mesa")]
        {self.display_irq}
        #[cfg(not(feature="test-browser-mesa"))]
        {self.state(|s|s.display.wake_source())}
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn notify_compositor(&self) {
        self.compositor_epoch.fetch_add(1,Ordering::Release);
        if let Some(wake)=self.compositor_wait.get() {wake.notify().unwrap_or_else(|_|self.die());}
    }
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn quit_after_producers(&self) {
        self.assert_owner();self.shutdown();self.runtime.get().request_quit();
    }
    #[cfg(feature="test-browser-smp")]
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
        self.state(|s| s.retire_http(self.immortal()))
    }
    #[cfg(feature="test-browser-smp")]
    fn poll_http(&self) {
        let tasks = self.state(|s| s.native_completions(self.immortal()));
        for task in tasks {
            // SAFETY: owner-local capture retains its Supervisor Delivery and
            // borrowed descriptors; reserved capacity covers every live lease.
            if unsafe { self.runtime.get().try_enqueue_native(task) }.is_err() { self.die(); }
        }
    }
    pub fn callbacks(&self) -> Callbacks {
        self.callbacks
    }
    /// Ensure capacity for one contiguous raster allocation before entering the registry.
    /// This is explicit desktop resource growth, never an allocator hook.
    pub(crate) fn ensure_heap(&self, bytes: usize) -> Result<(),()> {
        if !cfg!(any(feature="test-browser-desktop-media",feature="test-browser-nvidia")) {return Ok(());}
        self.check();
        let layout=core::alloc::Layout::from_size_align(bytes,1).map_err(|_|())?;
        let _mask=self.irq_mask();
        if crate::HEAP.can_allocate(layout) {return Ok(());}
        let used=crate::HEAP.used_bytes();let capacity=crate::HEAP.capacity_bytes();
        let (_,free,largest)=self.frames.availability();
        // SAFETY: constructor retains genuine Frames and unchanged mappings;
        // this CPU holds its local IRQ mask. Heap publication and frame leases
        // use cross-CPU exclusion; other CPUs may allocate concurrently.
        // No allocator/Host lock is held. Growth never calls foreign code,
        // yields or reenters; an incoming service Frame remains owned until
        // consume_frame completes and invokes its separate release callback.
        let result=unsafe {crate::heap_growth::grow(&crate::HEAP,self.frames,bytes)};
        let fits=result.is_ok() && crate::HEAP.can_allocate(layout);
        crate::browser_guest::native_failure(format_args!("heap-demand bytes={bytes} used={used} capacity={capacity} frames-free={free} frames-largest={largest} growth={result:?} new-capacity={} fits={fits}",crate::HEAP.capacity_bytes()));
        if fits {Ok(())} else {Err(())}
    }
    /// Runtime must have been constructed with precisely this owner. Immutable
    /// one-time activation after both objects are immortal, before ABI exports.
    /// # Safety
    /// `runtime` was constructed from this exact owner, and no ABI calls or
    /// producers can enter until this installation and parent export slots finish.
    pub unsafe fn activate(&'static self, runtime: &'static OwnerRuntime) {
        self.assert_owner();
        self.runtime.install(runtime);
        self.identity.install(self);
        QUEUE.install(runtime);
        SERVICES.install(self);
        let _mask=self.irq_mask();
        let interaction=Box::leak(Box::new(aluminos_browser_interaction::Runtime::new(self)));
        INTERACTION.install(interaction)
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn with_gpu<T>(&self,run:impl FnOnce(&mut crate::browser_gpu::Backend)->T)->T {
        self.check();
        if crate::arch::runtime::host_mask_depth()!=0 || self.compositor.load(Ordering::Acquire)!=self.wake.current_id().unwrap_or_else(|_|self.die()).get() {self.die();}
        // SAFETY: only this dedicated task can enter; no callback reenters GPU
        // access, and no State/seat/IRQ lock is held across Mesa calls. Capture
        // destruction may enter the independent metadata registry.
        run(unsafe {&mut *self.gpu.as_ref().expect("GPU compositor").get()})
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn request_compositor_stop(&self) {
        self.assert_owner();
        let _=self.compositor_stop.compare_exchange(0,1,Ordering::AcqRel,Ordering::Acquire);
        self.notify_compositor();
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn compositor_stopped(&self)->bool {
        self.assert_owner();self.compositor_stop.load(Ordering::Acquire)==2
    }
    #[cfg(feature="test-browser-mesa")]
    fn retire_compositor(&self)->bool {
        if self.compositor_stop.load(Ordering::Acquire)==2 {return true;}
        if let Some((index,..))=self.with_gpu(|gpu|gpu.poll()).unwrap_or_else(|_|self.die()) {
            self.state(|s|s.complete_gpu_frame(index,self.host.now_ns()).unwrap_or_else(|_|self.die()));
        }
        // Ordinary input progress deliberately does not wait for other outputs.
        // Terminal retirement must instead finish every submitted GPU frame.
        if !self.with_gpu(|gpu|gpu.retirement_ready()).unwrap_or_else(|_|self.die()) {return false;}
        // State carries the matching publication/input acknowledgement. Do not
        // claim stopped while its submitted layout still awaits retirement.
        if !self.state(|s|s.poll_pending_output().unwrap_or_else(|_|self.die())) {return false;}
        #[cfg(feature="test-browser-skia")]
        if !self.with_gpu(|gpu|gpu.drain_painting()).unwrap_or_else(|_|self.die()) {return false;}
        let (buffers,bytes)=self.with_gpu(|gpu|gpu.shutdown()).unwrap_or_else(|_|self.die());
        crate::browser_guest::native_failure(format_args!("gpu-compositor stopped buffers={buffers} bytes={bytes} pending=0"));
        crate::mesa_runtime::clear_stack();
        self.compositor_stop.store(2,Ordering::Release);
        true
    }
    #[cfg(feature="test-browser-skia")]
    pub(crate) fn application_time(&self)->u64 {self.host.now_ns()}
    #[cfg(feature="test-browser-skia")]
    pub(crate) fn application_frames(&self)->&'static crate::frame_owner::Frames {self.frames}
    #[cfg(feature="test-browser-skia")]
    pub(crate) fn import_window_image(&self,image:&crate::mesa_gpu::PublishedGpuImage)->Result<aluminos_scene::GpuImage,i32>{
        self.with_gpu(|gpu|unsafe{gpu.import_window_image(image)})
    }
    fn poll_input(&self)->bool {
        self.assert_state_context();
        #[cfg(feature="test-browser-mesa")]
        let mut gpu_progress=false;
        #[cfg(feature="test-browser-mesa")]
        {
            let request=self.refresh_request.swap(0,Ordering::AcqRel);
            if request!=0 {
                let index=(request>>32) as usize;
                let rate=request as u32;
                if self.with_gpu(|gpu|gpu.select_refresh(index,rate)).is_ok() {
                    self.output_timing[index].1.store(u64::from(rate),Ordering::Release);
                    self.state(|s|s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision"));
                }
                gpu_progress=true;
            }
        }
        #[cfg(feature="test-browser-skia")]
        {gpu_progress|=crate::desktop_window::tick(self);}
        #[cfg(feature="test-browser-mesa")]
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
        // Admit page work after retiring the previous composition and before
        // input can submit the next one. Otherwise continuous window motion
        // keeps pending=true at every producer poll and starves page raster.
        #[cfg(feature="test-browser-skia")]
        if self.gpu.is_some() {unsafe extern "C" {fn aluminos_gpu_renderer_pump()->bool;} gpu_progress|=unsafe {aluminos_gpu_renderer_pump()};}
        #[cfg(feature="test-browser-skia")]
        if self.gpu.is_some() && let Some((image,capture,revision))=self.with_gpu(|gpu|gpu.poll_painting()).unwrap_or_else(|error| {
            crate::browser_guest::native_failure(format_args!("gpu-painting import error={error}"));self.die()
        }) {
            gpu_progress=true;
            self.state(|s|s.adopt_gpu_image(image,&capture,revision)).unwrap_or_else(|_|self.die());
        }
        let progressed;
        let ready=self.state(|s|s.poll_pending_output().unwrap_or_else(|_|self.die()));
        #[cfg(feature="test-browser-shell")]
        let mut frames=if ready {let _mask=self.irq_mask();self.shell_frames.lock().take_ready()} else {Vec::new()};
        let schedule = {
            let _mask=self.irq_mask();
            let mut input=self.inputs.lock();
            let mode=self.state(|s| {
                let mode=s.poll_output(|bytes|self.ensure_heap(bytes)).unwrap_or_else(|_|self.die());
                if mode.is_some() {s.present_output(&self.surfaces,self.host).unwrap_or_else(|_|self.die());}
                (mode,s.output_suspended())
            });
            let (mode,suspended)=mode;
            if let Some(resizes)=mode {
                let NativeSeat{routing,pending,..}=&mut *input;
                if suspended {routing.suspend_output(pending);}
                else {routing.replace_output_commands(pending,resizes);}
            }
            // Keep draining physical reports while DOM delivery is BUSY. The
            // device ring is smaller than the owner queue; pausing device polls
            // here loses key/release reports during a burst.
            {
                let mut batches=crate::browser_input::Batches::default();
                for device in &mut input.devices {
                    batches.device_boundary();
                    device.poll(256,&mut batches).unwrap_or_else(|_|self.die());
                }
                #[cfg(all(feature="test-browser-shell",feature="test-network"))]
                if let Some((x,y,action))=crate::remote_control::take_pointer() {
                    use aluminos_input::{Axis,Button,Event};
                    batches.0.push(alloc::vec![Event::Absolute{axis:Axis::X,position:x},Event::Absolute{axis:Axis::Y,position:y}]);
                    if action!=0 {
                        batches.0.push(alloc::vec![Event::Button{button:Button::Primary,pressed:action==1}]);
                    }
                }
                #[cfg(feature="test-browser-skia")]
                crate::desktop_window::route_input(&mut batches.0);
                if !batches.0.is_empty() {
                    let input_start=batches.oldest_observation().unwrap_or_else(||self.host.now_ns());
                    if input.deferred_start.is_none() {
                        crate::ux_trace::record(input_start,1,0,0,batches.0.iter().map(|b|b.len()).sum::<usize>() as u64);
                        input.deferred_start=Some(input_start);
                    }
                    #[cfg(all(feature="native-primary-idle",feature="native-primary-idle-activity"))]
                    if !suspended && batches.0.iter().any(|events|!events.is_empty()) {self.host.note_primary_idle_activity();}
                    #[cfg(feature="test-browser-google")]
                    if crate::browser_diagnostics::verbose_diagnostics() {
                        for events in &batches.0 {
                            let stamp=self.host.now_ns();
                            #[cfg(feature="test-input-latency")]
                            crate::browser_guest::latency_record(format_args!("physical-input ns={stamp} events={events:?}"));
                            #[cfg(not(feature="test-input-latency"))]
                            crate::application_runtime::record(format_args!("physical-input ns={stamp} events={events:?}"));
                        }
                    }
                }
                input.deferred_batches.append(&mut batches.0);
                let input_start=if ready {input.deferred_start.take()} else {None};
                if ready {batches.0=core::mem::take(&mut input.deferred_batches);}
                let NativeSeat {routing,pending,..}=&mut *input;
                progressed=ready && self.state(|s|self.composite_frame(s,
                    #[cfg(feature="test-browser-shell")] &mut frames,
                    |s| {
                        let input_start=input_start?;
                        let mut redraw=false;
                        if suspended {
                            if crate::browser_diagnostics::verbose_diagnostics() {
                                let reports:usize=batches.0.iter().map(|b|b.len()).sum();
                                crate::browser_guest::native_failure(format_args!("output-suspended-drain reports={reports}"));
                            }
                        } else {
                            for events in &batches.0 {redraw |= s.route_input(routing,events,pending).unwrap_or_else(|_|self.die());}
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
        #[cfg(feature="test-browser-shell")]
        {
            let _mask=self.irq_mask();drop(frames);
            let retired=self.state(|s|self.shell_frames.lock().retire(|view|s.accepts_view(view)));
            drop(retired);
        }
        #[cfg(feature="test-browser-mesa")]
        if self.gpu.is_some() && self.with_gpu(|gpu|gpu.can_compose()).unwrap_or_else(|_|self.die())
            && let Some((index,frame,expected,serial,rows))=self.state(|s|s.capture_gpu_frame(self.host).unwrap_or_else(|_|self.die())) {
            self.with_gpu(|gpu|gpu.submit(index,&frame,expected,serial,rows)).unwrap_or_else(|_|self.die());
            #[cfg(feature="test-browser-skia")]
            {unsafe extern "C" {fn aluminos_gpu_renderer_activity();} unsafe {aluminos_gpu_renderer_activity();}}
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
        #[cfg(feature="test-browser-mesa")]
        {return progressed || gpu_progress;}
        #[cfg(not(feature="test-browser-mesa"))]
        progressed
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
        let _mask=owner.irq_mask();
        if !owner.inputs.lock().delivery.retire() {owner.die();}
    }
    fn chrome_handoff(&self)->Option<Result<crate::browser_input::Dispatch,u32>> {
        use crate::browser_input::{Command,Dispatch};
        use crate::browser_services::ChromeHandoff;
        if !self.state(|s|s.handoff.is_some()) {return None;}
        match crate::browser_input::dispatch(Command::Focus(true)) {
            Ok(Dispatch::Busy)=>return Some(Ok(Dispatch::Busy)),
            Ok(Dispatch::Completed)=>{},
            Ok(_)=>return Some(Err(15)),Err(e)=>return Some(Err(e)),
        }
        let action=self.state(|s|s.handoff.take().unwrap());
        let result=match &action {
            ChromeHandoff::Close=>Ok(Dispatch::Completed),
            ChromeHandoff::Forward(command)=>crate::browser_input::dispatch(*command),
            ChromeHandoff::Navigate(url)=>{
                #[cfg(feature="test-page-load")]
                crate::browser_guest::native_failure(format_args!("page-load-navigation ns={}", self.host.now_ns()));
                let result=crate::browser_input::navigate(url);
                if matches!(result,Ok(Dispatch::Completed)) {
                    crate::browser_guest::native_failure(format_args!("url navigate={url} accepted"));
                }
                result
            },
        };
        {let _mask=self.irq_mask();drop(action);}
        if matches!(result,Ok(Dispatch::Rejected(_))) {
            self.state(|s|{s.chrome.reject();s.refresh_chrome().unwrap_or_else(|_|self.die());s.render();s.present_output(&self.surfaces,self.host).unwrap_or_else(|_|self.die());});
        }
        Some(result)
    }
    fn dispatch_input(&self,command:crate::browser_input::Command)->Result<crate::browser_input::Dispatch,u32> {
        use crate::browser_input::{Command,Dispatch};
        use crate::browser_services::ChromeHandoff;
        // Once system shutdown starts, drain physical releases without
        // entering DOM objects whose producers are already being joined.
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
            #[cfg(feature="native-smp")]
            {self.start_usb_consumer();}
            #[cfg(not(feature="native-smp"))]
            {
            let _mask=self.irq_mask();
            for device in &mut self.inputs.lock().devices {device.storage_diagnostic();}
            }
            return Ok(Dispatch::Completed);
        }
        if crate::browser_input::requests_shutdown(command) {
            crate::browser_guest::request_shutdown();
            return Ok(Dispatch::Completed);
        }
        #[cfg(feature="test-browser-shell")]
        if let Some(result)=crate::shell_native::dispatch(self,command) {return result;}
        if let Some(result)=self.chrome_handoff() {return result;}
        #[cfg(feature="test-browser-audio-controls")]
        if let Command::Key{key:aluminos_input::Key::Us(key @ ('d'|'f')),state:aluminos_input::KeyState::Pressed,..}=command {
            self.assert_owner();
            return crate::browser_audio::diagnostic_control(if key=='d'{1}else{2}).map(|()|Dispatch::Completed);
        }
        let active=self.state(|s|s.chrome.focused());
        if command==Command::AddressFocus {
            if !active {
                match crate::browser_input::dispatch(Command::Focus(false))? {
                    Dispatch::Busy=>return Ok(Dispatch::Busy),Dispatch::Completed=>{},_=>return Err(15),
                }
            }
            self.state(|s| {
                let mut i=self.interaction.try_borrow_mut().unwrap_or_else(|_|self.die());
                s.chrome.focus(&mut i).map_err(|_|15u32)?;
                s.clear_preedit();s.refresh_chrome().map_err(|_|15u32)?;s.render();
                s.present_output(&self.surfaces,self.host).map_err(|_|8u32)
            })?;
            return Ok(Dispatch::Completed);
        }
        if let Command::Key{key,state,..}=command {
            self.state(|s| {
                let mut i=self.interaction.try_borrow_mut().unwrap_or_else(|_|self.die());
                if let Some(action)=s.chrome.key(&mut i,key,state).map_err(|_|15u32)? {
                    s.chrome.blur(&mut i).map_err(|_|15u32)?;
                    s.handoff=Some(match action {
                        crate::browser_chrome::Action::Close=>ChromeHandoff::Close,
                        crate::browser_chrome::Action::Navigate(url)=>ChromeHandoff::Navigate(url),
                    });
                }
                if active && state!=aluminos_input::KeyState::Released {s.chrome_dirty=true;}
                Ok::<_,u32>(())
            })?;
            if active {return self.chrome_handoff().unwrap_or(Ok(Dispatch::Completed));}
        }
        if active {
            if matches!(command,Command::Pointer{kind:0,..}|Command::Focus(false)) {
                self.state(|s| {
                    let mut i=self.interaction.try_borrow_mut().unwrap_or_else(|_|self.die());
                    s.chrome.blur(&mut i).map_err(|_|15u32)?;
                    if matches!(command,Command::Pointer{..}) {s.handoff=Some(ChromeHandoff::Forward(command));}
                    s.refresh_chrome().map_err(|_|15u32)?;s.render();s.present_output(&self.surfaces,self.host).map_err(|_|8u32)
                })?;
                if let Some(result)=self.chrome_handoff() {return result;}
            }else if matches!(command,Command::Pointer{..}) {return Ok(Dispatch::Completed);}
        }
        crate::browser_input::dispatch(command)
    }
    fn flush_chrome(&self) {
        self.state(|s| {
            if !s.chrome_dirty {return;}
            s.refresh_chrome().unwrap_or_else(|_|self.die());s.render();
            s.present_output(&self.surfaces,self.host).unwrap_or_else(|_|self.die());
            let d=s.chrome.display();
            // Actual editor snapshots after successful scanout publication.
            if s.chrome.focused() && d.text=="你好" && d.preedit.is_none() {
                crate::browser_guest::native_failure(format_args!("url text=你好 presented"));
            }
            if s.chrome.focused() && d.text=="https://aluminos.test/browserx" && d.preedit.is_none() {
                crate::browser_guest::native_failure(format_args!("url latin-edit=browserx presented"));
            }
        });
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
                #[cfg(feature="test-browser-google")]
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
        if !crate::browser_guest::shutdown_requested() {
            self.flush_chrome();
            self.refresh_input_overlay();
        }
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn active_input_view(&self)->Option<u64> {
        let (surface,target)={let _mask=self.irq_mask();let inputs=self.inputs.lock();(inputs.routing.active_surface(),inputs.routing.active_view())};
        if let Some(view)=surface {return self.state(|s|s.accepts_view(view).then_some(view));}
        self.state(|s|match target {
            None=>Some(1),Some(None)=>s.shell_view,
            Some(Some(window))=>s.window_registry.live().find(|(_,_,w,_,closing)|*w==window && !closing).map(|(_,view,_,_,_)|view.0),
        })
    }
    pub fn refresh_input_overlay(&self) {
        self.assert_owner();
        if self.state(|s|s.chrome.focused()||s.handoff.is_some()) {return;}
        crate::browser_input::overlay(self).unwrap_or_else(|status| {
            crate::browser_guest::native_failure(format_args!("overlay status={status}"));self.die()
        });
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn observe_editor(&self,snapshot:&crate::browser_input::Snapshot) {
        let key=(snapshot.view_id,snapshot.editor_id,snapshot.session.generation,snapshot.focused,snapshot.selection_start,snapshot.selection_end,snapshot.composing);
        let changed={let _mask=self.irq_mask();let mut input=self.inputs.lock();
            if input.editor_snapshot==Some(key) {false}else{input.editor_snapshot=Some(key);true}};
        if changed {crate::browser_guest::native_failure(format_args!("editor-snapshot view={} editor={} generation={} focused={} selection={}..{} composing={}",key.0,key.1,key.2,key.3,key.4,key.5,key.6));}
    }
    pub fn update_preedit(&self,snapshot:&crate::browser_input::Snapshot,bytes:&[u8])->Result<(),u32> {
        self.state(|s| {
            if s.update_preedit(snapshot,bytes).map_err(|_|15u32)? {
                s.present_output(&self.surfaces,self.host).map_err(|_|8u32)?;
                // Finite test-browser observation: acknowledge the complete
                // authentic C++ snapshot only after actual native presentation.
                if snapshot.focused!=0 && snapshot.composing!=0 && bytes==b"nihao" {
                    crate::browser_guest::native_failure(format_args!("preedit=nihao presented"));
                }
            }
            Ok(())
        })
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn refresh_choices(&self,index:usize)->&[u32] {
        self.output_timing.get(index).map_or(&[],|(_,_,rates)|rates.as_slice())
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn request_refresh(&self,index:usize,rate:u32)->bool {
        self.assert_owner();
        if !self.refresh_choices(index).contains(&rate) {return false;}
        if self.output_timing[index].1.load(Ordering::Acquire)==u64::from(rate) {return true;}
        let request=((index as u64)<<32)|u64::from(rate);
        if self.refresh_request.compare_exchange(0,request,Ordering::AcqRel,Ordering::Acquire).is_err() {return false;}
        self.notify_compositor();
        true
    }
    pub fn clear_preedit(&self) {
        self.state(|s| {if s.clear_preedit(){s.present_output(&self.surfaces,self.host).unwrap_or_else(|_|self.die());}})
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn output_timing(&self,index:usize)->Option<(u64,u32)> {
        self.assert_owner();
        #[cfg(feature="test-browser-mesa")]
        { self.output_timing.get(index).map(|(id,rate,_)|(*id,rate.load(Ordering::Acquire) as u32)) }
        #[cfg(not(feature="test-browser-mesa"))]
        { let _=index;None }
    }
    pub(crate) fn state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        self.assert_state_context();
        let _mask = self.irq_mask();
        let mut s = self.state.lock();
        f(&mut s)
    }
    fn surfaces<R>(&self, operation: &str, f: impl FnOnce(&crate::native_surfaces::Registry<ThreadId>) -> Result<R, crate::native_surfaces::Error>) -> R {
        self.check();
        let _mask = self.irq_mask();
        f(&self.surfaces).unwrap_or_else(|error| {
            crate::browser_guest::native_failure(format_args!("surface operation={operation} error={error:?}"));
            self.die()
        })
    }
    fn immortal(&self) -> &'static Self {
        self.identity.get()
    }
    /// # Safety
    /// Task captures obey the executor's owner/callback lifetime contract. On
    /// Err ownership remains with the caller; no capture was run or destroyed.
    pub(crate) unsafe fn try_enqueue(&self,task:BrowserTask)->Result<(),BrowserTask> {
        self.assert_owner();
        // SAFETY: forwarded unchanged from the caller; rejection retains ownership.
        unsafe {self.runtime.get().try_enqueue(task)}
    }
    pub(crate) fn enqueue(&self, mut tasks: Vec<BrowserTask>) {
        // Reverse while masked so pop preserves HTTP wire/event order. Queue
        // adoption/notify occurs after dropping the service state borrow/mask.
        {
            let _mask = self.irq_mask();
            tasks.reverse();
        }
        loop {
            let task = {
                let _mask = self.irq_mask();
                tasks.pop()
            };
            let Some(task) = task else { break };
            unsafe { self.runtime.get().enqueue(task) }
        }
        let _mask = self.irq_mask();
        drop(tasks);
    }
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn start_http_service(&self) {
        self.assert_owner();
        let http={let _mask=self.irq_mask();self.state.lock().http_channel()};
        http.start().unwrap_or_else(|_|self.die());
    }
    #[cfg(feature="native-smp")]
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
    #[cfg(feature="native-smp")]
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
    #[cfg(feature="native-smp")]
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
                if !cancel {for device in &mut self.inputs.lock().devices {device.storage_consumer_finished(&mut clients);}}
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
        #[cfg(feature="native-smp")]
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
        #[cfg(feature="native-smp")]
        self.finish_usb_consumer(true);
        #[cfg(feature="test-browser-mesa")]
        self.request_compositor_stop();
        #[cfg(feature="test-browser-smp")]
        crate::browser_smp::detach_input();
        let tasks = self.state(|s| s.shutdown(self.immortal()));
        self.enqueue(tasks)
    }
}
unsafe impl NativeServices for BrowserOwner {
    const IDLE_TRACE: bool = cfg!(feature="test-browser-idle-counters");
    fn observe(&self, event: aluminos_executor::Observation) {
        #[cfg(feature="test-browser-idle-counters")]
        crate::browser_idle::COUNTERS.observe(event);
        #[cfg(not(feature="test-browser-idle-counters"))]
        let _=event;
    }
    const TIMER_TRACE: bool = cfg!(feature="test-deadline-trace");
    fn timer_trace_now_ns(&self)->u64 {self.host.now_ns()}
    fn timer_dispatched(&self, due:u64, start:u64) {
        #[cfg(feature="test-deadline-trace")]
        crate::deadline_trace::timer(due,start);
        #[cfg(not(feature="test-deadline-trace"))]
        let _=(due,start);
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
        #[cfg(feature="native-smp")]
        self.finish_usb_consumer(false);
        #[cfg(feature="test-smp-browser-owner")] crate::browser_http_probe::progress(0);
        let started=if cfg!(feature="test-browser-google") { self.host.now_ns() } else {0};
        let tasks = self.state(|s| s.poll(self.immortal(), self.now_ms()));
        self.enqueue(tasks);
        #[cfg(feature="test-browser-smp")]
        self.poll_http();
        let network_done=if cfg!(feature="test-browser-google") { self.host.now_ns() } else {0};
        // Only the device-backed compositor moves input service off this
        // owner. A CPU-rendered shell still drains its physical input here.
        #[cfg(feature="test-browser-mesa")]
        if self.gpu.is_none() {self.poll_input();}
        #[cfg(not(feature="test-browser-mesa"))]
        self.poll_input();
        if cfg!(feature="test-browser-google") {
            static COUNT: AtomicU64=AtomicU64::new(0);
            static NETWORK: AtomicU64=AtomicU64::new(0);
            static INPUT: AtomicU64=AtomicU64::new(0);
            let now=self.host.now_ns();
            let network=NETWORK.fetch_add(network_done.saturating_sub(started),Ordering::Relaxed)+network_done.saturating_sub(started);
            let input=INPUT.fetch_add(now.saturating_sub(network_done),Ordering::Relaxed)+now.saturating_sub(network_done);
            let count=COUNT.fetch_add(1,Ordering::Relaxed)+1;
            if crate::browser_diagnostics::verbose_diagnostics() && count%4096==0 { crate::browser_guest::native_failure(format_args!("service-poll count={count} network-total-ns={network} input-total-ns={input}")); }
        }
        #[cfg(feature="test-browser-idle-counters")]
        {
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
        #[cfg(feature="test-browser-smp")]
        let (interrupt_input,input_ready)={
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
        #[cfg(not(feature="test-browser-smp"))]
        let (interrupt_input,input_ready)=(false,false);
        if input_ready {
            #[cfg(feature="test-browser-idle-counters")]
            crate::browser_idle::COUNTERS.add(crate::browser_idle_counters::Counter::InputReady,1);
            return;
        }
        let deadline=if interrupt_input {deadline_ns} else {
            let poll=self.host.now_ns().checked_add(10_000_000).unwrap_or_else(||self.die());
            Some(deadline_ns.unwrap_or(poll).min(poll))
        };
        // The shared native adapter arbitrates compare/registration with remote
        // wake under WaitDomain exclusion; no service borrow spans the switch.
        #[cfg(feature="test-smp-browser-owner")]
        crate::browser_smp_probe::before_wait();
        #[cfg(feature="test-browser-idle-counters")]
        let idle_wait_start={let now=self.host.now_ns();crate::browser_idle::COUNTERS.wait_enter(now,deadline);now};
        let wait_start = self.host.now_ns();
        let previous = crate::application_runtime::foreground_wait_begin();
        let _outcome=self.wake.wait(epoch,observed,deadline).unwrap_or_else(|_|self.die());
        crate::application_runtime::foreground_wait_end(previous, self.host.now_ns().saturating_sub(wait_start));
        #[cfg(feature="test-browser-idle-counters")]
        {
            use crate::browser_idle_counters::Outcome;
            let outcome=match _outcome {aluminos_scheduler::WaitResult::Changed=>Outcome::Changed,aluminos_scheduler::WaitResult::Woken=>Outcome::Woken,aluminos_scheduler::WaitResult::TimedOut=>Outcome::TimedOut};
            crate::browser_idle::COUNTERS.wait_return(idle_wait_start,self.host.now_ns(),outcome);
        }
        #[cfg(feature="test-smp-browser-owner")]
        crate::browser_smp_probe::after_wait();
    }
    fn notify(&self) {
        self.check();
        let _awoken=self.wake.notify().unwrap_or_else(|_|self.die());
        #[cfg(feature="test-browser-idle-counters")]
        {
            use crate::browser_idle_counters::Counter;
            crate::browser_idle::COUNTERS.add(Counter::Notify,1);
            crate::browser_idle::COUNTERS.add(Counter::Awoken,_awoken as u64);
        }
        #[cfg(feature="test-smp-browser-owner")]
        crate::browser_smp_probe::notified();
    }
    #[track_caller]
    fn fatal(&self) -> ! {
        self.die()
    }
}

unsafe impl Services for BrowserOwner {
    unsafe fn start(&self, r: *const Request) -> u32 {
        self.assert_owner();
        let _ = self.runtime.get();
        if r.is_null() {
            return 8;
        }
        self.state(|s| unsafe { s.start(self, &*r, self.now_ms()) })
    }
    unsafe fn start_streamed(&self, request: *const Request) -> u32 {
        self.assert_owner();
        let _ = self.runtime.get();
        if request.is_null() { return 8; }
        self.state(|state| unsafe { state.start_streamed(self, &*request, self.now_ms()) })
    }
    fn pause_response(&self, id: u64, paused: bool) -> u32 {
        self.assert_owner();
        self.state(|state| state.pause_response(id, paused))
    }
    fn cancel(&self, id: u64) {
        let tasks = self.state(|s| s.cancel(self.immortal(), id));
        self.enqueue(tasks)
    }
    unsafe fn present(&self, f: Frame) {
        self.assert_owner();
        let _ = self.runtime.get();
        if f.release.is_none() {
            self.die()
        }
        // consume_frame releases after processor returns, including every normal
        // rejection. No state/Host/IRQ borrow spans the foreign release callback.
        let before = self.host.now_ns();
        let trace_view=f.view_id;
        let mut composed_ns=0;
        let mut scanout_ns=0;
        let mut published=false;
        let shown = unsafe {
            aluminos_browser_services::consume_frame(f, |f| {
                // Reject malformed descriptors before acquiring more memory;
                // the foreign owner is released by consume_frame on every exit.
                let row=(f.width as usize).checked_mul(4).ok_or(())?;
                let length=f.stride.checked_mul(f.height as usize).ok_or(())?;
                let copied=row.checked_mul(f.height as usize).ok_or(())?;
                if f.format!=1 || f.alpha_type!=1 || f.width==0 || f.height==0
                    || f.stride<row || length>isize::MAX as usize || f.pixels.is_null()
                    || (f.pixels as usize).checked_add(length).is_none()
                    || !self.state(|s|s.accepts_view(f.view_id)) {return Err(());}
                self.ensure_heap(copied)?;
                #[cfg(feature="test-browser-shell")]
                let submission=self.shell_submission();
                self.state(|s| {
                    let start=if cfg!(feature="test-browser-google") {self.host.now_ns()} else {0};
                    if !s.present(f,#[cfg(feature="test-browser-shell")] submission)? {return Ok(());}
                    let composed=if cfg!(feature="test-browser-google") {self.host.now_ns()} else {0};
                    composed_ns=composed.saturating_sub(start);
                    let result=s.present_output(&self.surfaces,self.host).map_err(|_| ());
                    published=result.is_ok();
                    if cfg!(feature="test-browser-google") {scanout_ns=self.host.now_ns().saturating_sub(composed);}
                    result
                })
            })
        };
        if published {trace_presented(self.host.now_ns(),trace_view);}
        if shown.is_err() {
            crate::browser_guest::native_failure(format_args!("presentation rejected"));
        }
        if cfg!(feature="test-browser-google") && crate::browser_diagnostics::verbose_diagnostics() {
            let now = self.host.now_ns();
            crate::browser_guest::native_failure(format_args!("presentation ok={} ns={} elapsed-ns={} compose-ns={composed_ns} scanout-ns={scanout_ns}",
                shown.is_ok(), now, now.saturating_sub(before)));
        }
    }
}

fn activation_fatal() -> ! {
    crate::component_runtime::fatal("browser-owner-activation")
}
aluminos_browser_runtime::export_browser_runtime!(
    QUEUE,
    BrowserOwner,
    QUEUE_CAPACITY,
    activation_fatal
);
aluminos_browser_services::export_browser_services!(SERVICES, BrowserOwner, activation_fatal);

// SAFETY: same sole authenticated engine owner and real Host mask as the queue.
// This exclusively borrows the persistent system Interaction, never calls C++,
// pumps or schedules while the borrow is live.
unsafe impl aluminos_browser_interaction::NativeServices for BrowserOwner {
    type Mask=IrqMask<'static>;
    fn is_owner(&self)->bool {(self.hooks.context)() && self.wake.is_owner().unwrap_or_else(|_|self.die())}
    fn enter_native(&self)->Self::Mask {self.assert_owner();self.immortal().irq_mask()}
    fn with_interaction<R>(&self,f:impl FnOnce(&mut aluminos_interaction::Interaction)->R)->R {
        self.assert_owner();
        f(&mut self.interaction.try_borrow_mut().unwrap_or_else(|_|self.die()))
    }
    fn fatal(&self)->! {self.die()}
}
aluminos_browser_interaction::export_browser_interaction!(INTERACTION,BrowserOwner,activation_fatal);

// Native surface ABI. Caller obligations are in surface-v1.h and ADR0097.
// Context is checked on every call; only begin/create lend writable bytes and
// only finish ends that lease. No foreign callback runs under a native borrow.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_surface_v1_create(view: u64, width: u32, height: u32) -> crate::native_surfaces::WriteView {
    let owner = SERVICES.get();
    owner.assert_owner();
    if !owner.state(|s| s.accepts_view(view)) { owner.die(); }
    // The frozen adapter can acknowledge an obsolete bitmap ID without
    // presenting it during backing-store replacement. Retire the scene's old
    // reader before creating the new stores; preserve its pixels independently.
    // Owner-only State and its allocator mask exclude presentation/reentry.
    owner.state(|s| s.replace_backing_stores(view,|bytes|owner.ensure_heap(bytes)).unwrap_or_else(|_| owner.die()));
    if cfg!(feature = "test-browser-google") {
        let _mask = owner.irq_mask();
        crate::browser_guest::native_failure(format_args!("surface-create view={view} width={width} height={height} heap-used={} heap-capacity={}", crate::HEAP.used_bytes(), crate::HEAP.capacity_bytes()));
    }
    let layout = owner.state(|s| s.surface_layout(view,width, height));
    // Reserve room for the complete decorated backing store before taking the
    // registry lock. Pixel-copy paths already admit their own heap demand;
    // zero-copy producer surfaces must do the same on initial creation/resize.
    let (storage_width,storage_height)=layout.map(|l|(l.width,l.height)).unwrap_or((width,height));
    let bytes=(storage_width as usize).checked_mul(storage_height as usize)
        .and_then(|n|n.checked_mul(4)).filter(|&n|n>0 && n<=aluminos_browser_services::PIXEL_ADDRESS_LIMIT)
        .unwrap_or_else(||owner.die());
    owner.ensure_heap(bytes).unwrap_or_else(|_|owner.die());
    if cfg!(feature="test-browser-google") {
        if let Some(layout) = layout {
            crate::browser_guest::native_failure(format_args!("surface-layout output={}x{} body={},{} {}x{} stride={}",
                layout.width, layout.height, layout.x, layout.y, width, height, layout.width as usize * 4));
        }
    }
    owner.surfaces("create", |s| {
        let writer = owner.wake.current_id().unwrap_or_else(|_|owner.die());
        match layout {
            Some(layout) => s.create_in(view, width, height, layout, writer),
            None => s.create(view, width, height, writer),
        }
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_surface_v1_bind(handle: u64, producer: usize) {
    let owner = SERVICES.get();
    owner.assert_owner();
    owner.surfaces("bind", |s| s.bind(handle, producer, owner.wake.current_id().unwrap_or_else(|_|owner.die())));
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_surface_v1_begin(producer: usize) -> crate::native_surfaces::WriteView {
    let owner = SERVICES.get();
    owner.surfaces("begin", |s| s.begin(producer, owner.wake.current_id().unwrap_or_else(|_|owner.die())))
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_surface_v1_finish(handle: u64) {
    let owner = SERVICES.get();
    owner.surfaces("finish", |s| s.finish(handle, owner.wake.current_id().unwrap_or_else(|_|owner.die())));
    crate::ux_trace::record(owner.host.now_ns(),8,0,handle,0);
    #[cfg(feature="test-input-latency")]
    crate::browser_guest::latency_record(format_args!("input-latency stage=paint-complete ns={} handle={handle}",owner.host.now_ns()));
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_surface_v1_release(handle: u64) {
    let owner = SERVICES.get();
    owner.surfaces("release", |s| s.release(handle));
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_surface_v1_present(view: u64, address: usize) {
    let owner = SERVICES.get();
    owner.assert_owner();
    // Retain under the allocator mask and transfer directly to the scene. The
    // producer may only reacquire after this Image is replaced/dropped.
    let started=if cfg!(feature="test-browser-google") {owner.host.now_ns()} else {0};
    let mask = owner.irq_mask();
    #[cfg(feature="test-browser-shell")]
    let submission=owner.shell_submission();
    let (composed,published)=owner.state(|s| {
        if let Some((composed, copied, rectangles)) = s.present_surface(view, address, &owner.surfaces, owner.host, false)
            .unwrap_or_else(|_| owner.die()) {
            if crate::browser_diagnostics::verbose_diagnostics() {
                crate::browser_guest::native_failure(format_args!("surface-scanout direct=true browser-compose-bytes=0 copy-counter-delta={copied} damage-rectangles={rectangles}"));
            }
            return (composed,true);
        }
        let image = owner.surfaces("image", |s| s.image(view, address));
        if !s.present_image(view, image,#[cfg(feature="test-browser-shell")] submission).unwrap_or_else(|_| owner.die()) {
            return (started,false);
        }
        let composed=if cfg!(feature="test-browser-google") {owner.host.now_ns()} else {0};
        s.present_output(&owner.surfaces,owner.host).unwrap_or_else(|_| owner.die());
        (composed,true)
    });
    let finished=if cfg!(feature="test-browser-google") {owner.host.now_ns()} else {0};
    drop(mask);
    if published {trace_presented(owner.host.now_ns(),view);}
    if published && cfg!(feature="test-browser-google") {
        static COUNT: AtomicU64=AtomicU64::new(0);
        static COMPOSE: AtomicU64=AtomicU64::new(0);
        static SCANOUT: AtomicU64=AtomicU64::new(0);
        let compose=COMPOSE.fetch_add(composed.saturating_sub(started),Ordering::Relaxed)+composed.saturating_sub(started);
        let scanout=SCANOUT.fetch_add(finished.saturating_sub(composed),Ordering::Relaxed)+finished.saturating_sub(composed);
        let count=COUNT.fetch_add(1,Ordering::Relaxed)+1;
        #[cfg(feature="test-page-load")]
        crate::browser_guest::native_failure(format_args!("page-load-paint ns={finished} count={count}"));
        if crate::browser_diagnostics::verbose_diagnostics() && count%64==0 { crate::browser_guest::native_failure(format_args!("native-presentation count={count} compose-total-ns={compose} scanout-total-ns={scanout}")); }
    }
}

pub(crate) fn shell_owner()-> &'static BrowserOwner {SERVICES.get()}

/// Observation-only scalar boundary used by the native shell, on its owner.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_ux_trace_v1_record(kind:u64,view:u64,operation:u64,detail:u64) {
    let owner=SERVICES.get();owner.assert_owner();
    if (1..=13).contains(&kind) || (15..=17).contains(&kind) || kind==22 {
        crate::ux_trace::record(owner.host.now_ns(),kind,view,operation,detail);
    }
}

/// User Timing belongs to the WebContent task, not the shell owner. The
/// recorder only reads the shared monotonic clock and writes bounded scalars;
/// it never borrows the browser model or invokes a foreign callback.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_user_timing_v1_record(view:u64,name_hash:u64) {
    let owner=SERVICES.get();owner.check();
    crate::ux_trace::record(owner.host.now_ns(),22,view,name_hash,0);
}

// Frame watermarks are carried by the compositor callback, never sampled from
// the current model at presentation time (which could already be newer).
fn trace_presented(ns:u64,view:u64) {
    #[cfg(feature="test-browser-mesa")]
    {
        SERVICES.get().state(|s|s.gpu_publication(view,crate::ux_trace::frame_revision()));
        SERVICES.get().notify_compositor();return;
    }
    #[cfg(feature="test-browser-shell")]
    SERVICES.get().state(|s|s.observe_shell_scanout(ns));
    let revision=crate::ux_trace::frame_revision();
    crate::ux_trace::record(ns,if revision==0 {9} else {14},view,revision,0);
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_ux_trace_v1_revision()->u64 {
    SERVICES.get().assert_owner();crate::ux_trace::revision()
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_ux_trace_v1_enter_frame(revision:u64)->u64 {
    SERVICES.get().assert_owner();crate::ux_trace::enter_frame(revision)
}

// Raster commands retain the exact UI layout they were recorded against.
// These handle operations are callable by admitted rendering workers; only
// frame entry and publication run on the authentic engine owner.
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_frame_v1_capture(view:u64,width:u32,height:u32)->u64 {
    let owner=SERVICES.get();owner.assert_owner();let _mask=owner.irq_mask();
    let (configure,regions)=owner.state(|s| {
        if s.decoration_views.contains_key(&view) {s.decoration_regions.get(&view).cloned().unwrap_or((u64::MAX,Vec::new()))}
        else {(s.desktop.popup_capture_configure(view).unwrap_or_else(||s.applied_configure(view)),Vec::new())}
    });
    owner.shell_frames.lock().capture_regions(view,configure,(width,height),regions)
}
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_frame_v1_retain(id:u64) {
    let owner=SERVICES.get();owner.check();let _mask=owner.irq_mask();owner.shell_frames.lock().retain(id);
}
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_frame_v1_release(id:u64) {
    let owner=SERVICES.get();owner.check();let _mask=owner.irq_mask();owner.shell_frames.lock().release(id);
}
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_frame_v1_enter(id:u64)->u64 {
    let owner=SERVICES.get();owner.assert_owner();owner.shell_frame.swap(id,Ordering::Relaxed)
}

/// Browser owner stops rendering services before requesting GPU retirement.
#[cfg(feature="test-browser-mesa")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_compositor_v1_request_stop() {
    SERVICES.get().request_compositor_stop();
}

/// Dedicated compositor entry; called once by the native pthread bootstrap.
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_compositor_v1_enter() {
    let owner=SERVICES.get();owner.check();
    let id=owner.wake.current_id().unwrap_or_else(|_|owner.die()).get();
    if owner.wake.is_owner().unwrap_or_else(|_|owner.die())
        || owner.compositor.compare_exchange(0,id,Ordering::AcqRel,Ordering::Acquire).is_err() {owner.die();}
    crate::ux_trace::PAINT_TASK.select(id).unwrap_or_else(|_|owner.die());
    let _mask=owner.irq_mask();
    owner.compositor_wait.call_once(||owner.wake.for_current().unwrap_or_else(|_|owner.die()));
    drop(_mask);
    #[cfg(feature="test-browser-mesa")]
    {
        crate::browser_guest::mesa_compiler_enter();
        let driver=owner.with_gpu(|gpu|gpu.start()).unwrap_or_else(|error|{crate::browser_guest::native_failure(format_args!("gpu-compositor-create error={error}"));owner.die()});
        #[cfg(feature="test-browser-skia")]
        {unsafe extern "C" {fn aluminos_gpu_renderer_start();} unsafe {aluminos_gpu_renderer_start();}}
        crate::browser_guest::native_failure(format_args!("gpu-compositor backend={driver} owner=dedicated native-locks=none"));
    }
}
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_compositor_v1_tick()->u32 {
    let owner=SERVICES.get();owner.check();
    if owner.compositor.load(Ordering::Acquire)!=owner.wake.current_id().unwrap_or_else(|_|owner.die()).get() {owner.die();}
    // Observe before polling: a producer publishing between the empty poll
    // and wait registration invalidates the epoch predicate under WaitDomain.
    let observed=owner.compositor_epoch.load(Ordering::Acquire);
    #[cfg(feature="test-browser-mesa")]
    if owner.compositor_stop.load(Ordering::Acquire)!=0 {
        if owner.retire_compositor() {return 2;}
        // Renderer services must already be stopped here; only GPU retirement
        // is polled. A stale expired renderer timer must not cause busy waiting.
        let deadline=compositor_deadline::next(owner.host.now_ns(),0).unwrap_or_else(||owner.die());
        owner.compositor_wait.get().unwrap_or_else(||owner.die())
            .wait(&owner.compositor_epoch,observed,Some(deadline)).unwrap_or_else(|_|owner.die());
        return 1;
    }
    if !owner.poll_input() {
        // Render/display IRQs, input and producers notify this same epoch.
        // The timer is a bounded recovery poll, not a mandatory frame delay.
        let deadline=compositor_deadline::next(owner.host.now_ns(),owner.compositor_deadline.load(Ordering::Relaxed)).unwrap_or_else(||owner.die());
        owner.compositor_wait.get().unwrap_or_else(||owner.die())
            .wait(&owner.compositor_epoch,observed,Some(deadline)).unwrap_or_else(|_|owner.die());
    }
    // Nonzero means this tick already handled progress or idle waiting; the
    // existing native ABI must not add a second userspace sleep afterwards.
    1
}
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_compositor_v1_assert_owner() {
    let owner=SERVICES.get();owner.check();
    if owner.compositor.load(Ordering::Acquire)!=owner.wake.current_id().unwrap_or_else(|_|owner.die()).get() {owner.die();}
}
/// Called by the renderer on the GPU owner after pumping its Core queue.
/// Zero clears its timer; other values are absolute native monotonic nanoseconds.
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_compositor_v1_set_deadline(deadline:u64) {
    aluminos_compositor_v1_assert_owner();
    SERVICES.get().compositor_deadline.store(deadline,Ordering::Relaxed);
}
/// # Safety
/// The raster worker lends a completed BGRA premultiplied CPU surface, with
/// stride*height readable bytes, until this synchronous copy returns. No C++
/// object or borrowed pixel address escapes into the compositor's queue.
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_compositor_v1_pixels(capture:u64,revision:u64,pixels:*const u8,width:u32,height:u32,stride:usize) {
    let owner=SERVICES.get();owner.check();
    let _mask=owner.irq_mask();
    let capture=owner.shell_frames.lock().get(capture).unwrap_or_else(||owner.die());
    // Backing stores include resize slack. Only the captured viewport can be
    // published, so never transfer or retain the off-window allocation padding.
    let (visible_width,visible_height)=capture.viewport;
    if visible_width==0 || visible_height==0 || visible_width>width || visible_height>height {return;}
    let (width,height)=(visible_width,visible_height);
    let frame=Frame{view_id:capture.view,pixels,width,height,stride,format:1,alpha_type:1,owner:core::ptr::null_mut(),release:None};
    let bytes=(width as usize).checked_mul(height as usize).and_then(|n|n.checked_mul(4)).unwrap_or_else(||owner.die());
    owner.ensure_heap(bytes).unwrap_or_else(|_|owner.die());
    // SAFETY: the trusted raster worker owns the completed surface throughout
    // this call; copy_image checks shape, address arithmetic and pixel format.
    let image=unsafe {aluminos_browser_services::copy_image(&frame)}.unwrap_or_else(|error| {
        crate::browser_guest::native_failure(format_args!("frame-rejected view={} size={width}x{height} stride={stride} error={error:?} heap-used={} heap-capacity={}",capture.view,crate::HEAP.used_bytes(),crate::HEAP.capacity_bytes()));
        owner.die()
    });
    let displaced=owner.shell_frames.lock().publish(shell_frames::Ready{capture,image,revision});
    drop(displaced);
    owner.notify_compositor();
}

#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_surface_v1_try_begin(producer:usize)->crate::native_surfaces::WriteView {
    let owner=SERVICES.get();owner.check();let _mask=owner.irq_mask();
    match owner.surfaces.begin(producer,owner.wake.current_id().unwrap_or_else(|_|owner.die())) {
        Ok(view)=>view,
        Err(crate::native_surfaces::Error::Surface(aluminos_scene::SurfaceError::RetainedReaders))=>
            crate::native_surfaces::WriteView{handle:0,pixels:core::ptr::null_mut(),width:0,height:0,stride:0},
        Err(_)=>owner.die(),
    }
}
#[cfg(feature="test-browser-shell")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_compositor_v1_surface(capture:u64,revision:u64,address:usize) {
    let owner=SERVICES.get();owner.check();let _mask=owner.irq_mask();
    let capture=owner.shell_frames.lock().get(capture).unwrap_or_else(||owner.die());
    let image=owner.surfaces("compositor-image",|s|s.image(capture.view,address));
    let displaced=owner.shell_frames.lock().publish(shell_frames::Ready{capture,image,revision});
    drop(displaced);
    owner.notify_compositor();
}

#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_enabled(view:u64)->u32 {
    let owner=SERVICES.get();owner.state(|s|u32::from(s.gpu_content_enabled(view)))
}
#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_live(view:u64)->u32 {aluminos_gpu_v1_enabled(view)}
#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_notify() {SERVICES.get().notify_compositor();}
#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_can_record()->u32 {
    let owner=SERVICES.get();
    u32::from(owner.compositor_stop.load(Ordering::Acquire)==0 && owner.with_gpu(|gpu|gpu.can_record()).unwrap_or_else(|_|owner.die()))
}
#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_gpu_v1_context(out:*mut core::ffi::c_void)->u32 {
    let owner=SERVICES.get();
    u32::from(owner.with_gpu(|gpu|unsafe {gpu.skia_context(out)}).is_ok())
}
#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_paint_begin(view:u64,frame:u64) {
    let owner=SERVICES.get();
    let task=owner.wake.current_id().unwrap_or_else(|_|owner.die()).get();
    owner.with_gpu(|gpu|gpu.begin_paint_observation(view,frame,task)).unwrap_or_else(|_|owner.die());
}
#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_video_sample(view:u64,frame:u64,video:u64,timestamp:i64,duration:i64,sampled:i64,clock:i64,epoch:u64,flags:u32) {
    let owner=SERVICES.get();
    owner.with_gpu(|gpu|gpu.observe_video_sample(view,frame,video,timestamp,duration,sampled,clock,epoch,flags)).unwrap_or_else(|_|owner.die());
}
#[cfg(feature="test-browser-skia")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_gpu_v1_publish(id:u64,revision:u64,image:*const crate::mesa_gpu::PublishedGpuImage)->u32 {
    let owner=SERVICES.get();
    let capture={let _mask=owner.irq_mask();owner.shell_frames.lock().get(id).unwrap_or_else(||owner.die())};
    // The C++ producer lends the descriptor and transfers its one owner reference
    // on success. Only this authenticated GPU task may consume the callbacks.
    let image=unsafe {image.read()};
    owner.with_gpu(|gpu|gpu.accept_painting(image,capture,revision)).unwrap_or_else(|_|owner.die());
    1
}

#[cfg(feature="test-browser-mesa")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_gpu_v1_available()->bool { SERVICES.get().gpu.is_some() }
