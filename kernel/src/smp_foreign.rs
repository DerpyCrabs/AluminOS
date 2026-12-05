//! Composition root for unchanged libc foreign threads on admitted native homes.
use alloc::{boxed::Box, sync::Arc};
use core::{ffi::{c_char,c_void}, fmt::Write, ptr, sync::atomic::{AtomicBool,AtomicPtr,AtomicU64,Ordering}};
use aluminos_acpi::{host::{Host,InterruptState}, Psci};
use aluminos_scheduler::{context, home::Homes, wait::{Notify,WaitDomain}, Exit,Scheduler,Stack,Task,Tls,ThreadId};
use aluminos_libc_native_runtime::activation::{self,Allocator,Config,Principal,Startup,StatPolicy};
use aluminos_libc_thread_runtime::{NativeServices,StackInfo};
use aluminos_native_services::{self as native,Access,Permissions,Timestamp};
use crate::{arch,board,acpi_host::BootstrapHost,frame_owner::Frames,
    personality_backend::{Backend,AssignedComponentId,Hooks,PermissionPolicy},personality_threads,thread_runtime::ClockIrq};
type Runtime=activation::Runtime<Backend,128,8192,512>;
struct State {
    host:&'static BootstrapHost,
    frames:&'static Frames,
    prepared:&'static arch::cxx_image::Prepared,
    homes:Homes<ClockIrq<'static>>,
    domain:Arc<WaitDomain>,
    clock:board::network::SystemClock,
    console:spin::Mutex<board::Console>,
    psci:Psci,
}
struct Initial { id:ThreadId, stack:&'static arch::memory::owned::OwnedMapping, tls:&'static arch::personality_tls::Owner<'static> }
static STATE:AtomicPtr<State>=AtomicPtr::new(ptr::null_mut());
static INITIAL:AtomicPtr<Initial>=AtomicPtr::new(ptr::null_mut());
static CHILDREN:AtomicPtr<personality_threads::Backend>=AtomicPtr::new(ptr::null_mut());
static READY:AtomicU64=AtomicU64::new(0);
static DISPATCHERS:[AtomicU64;4]=[const{AtomicU64::new(0)};4];
static FINISHED:AtomicU64=AtomicU64::new(0);
static REAPED:AtomicU64=AtomicU64::new(0);
static OWNER_RETURNED:AtomicBool=AtomicBool::new(false);
static CONSTRUCTION:AtomicU64=AtomicU64::new(0);
static ACK:AtomicU64=AtomicU64::new(0);
static CHECKPOINTS:AtomicU64=AtomicU64::new(0);
static PROBE_PASSED:AtomicBool=AtomicBool::new(false);
struct Wake;
impl Notify for Wake {fn notify(&self,cpu:usize){arch::smp::notify_cpu(cpu);}}
fn state()->&'static State {
    // SAFETY: one release publication before MP release; immutable permanent
    // ownership, with explicit locks for mutable console and service metadata.
    unsafe{STATE.load(Ordering::Acquire).as_ref()}.expect("foreign state publication")
}
fn initial()->Option<&'static Initial>{
    // SAFETY: immutable authentic owners are retained before release publication.
    unsafe{INITIAL.load(Ordering::Acquire).as_ref()}
}
fn children()->Option<&'static personality_threads::Backend>{
    // SAFETY: permanent fully initialized adapter, published once before exports.
    unsafe{CHILDREN.load(Ordering::Acquire).as_ref()}
}
pub(crate) fn diagnostic(args:core::fmt::Arguments<'_>)->bool {
    // Bootstrap mapping deliberately tests rejection before this composition
    // root owns the console. Preserve the existing optional diagnostic contract.
    if STATE.load(Ordering::Acquire).is_null(){return false;}
    writeln!(&mut *state().console.lock(),"{args}").is_ok()
}
pub(crate) fn fatal()->! {
    diagnostic(format_args!("AluminOS: SMP-FOREIGN FAIL boundary"));
    let s=state();s.console.lock().drain().ok();board::exit(false,s.psci)
}
fn require<T,E:core::fmt::Debug>(value:Result<T,E>)->T{
    match value{Ok(v)=>v,Err(e)=>{diagnostic(format_args!("AluminOS: SMP-FOREIGN error={e:?}"));fatal()}}
}
fn cpu()->usize{arch::runtime::current_cpu_index().unwrap_or_else(||fatal())}
fn context_ok()->bool{
    crate::component_runtime::native_threads_allowed() && state().homes.current().is_ok()
}
fn entropy(bytes:&mut [u8])->native::Result<()>{
    if !context_ok(){return Err(native::Error::Denied);}
    arch::entropy::fill(bytes).map_err(|_|native::Error::Io)
}
fn wall()->native::Result<Timestamp>{
    let s=state();let (seconds,nanos)=s.clock.read(s.host.now_ns()).ok_or(native::Error::TimedOut)?;
    Ok(Timestamp{seconds:i64::try_from(seconds).map_err(|_|native::Error::Overflow)?,nanos})
}
fn output(bytes:&[u8]){
    let mut console=state().console.lock();
    for &byte in bytes {write!(&mut *console,"{}",byte as char).unwrap_or_else(|_|arch::halt());}
}
struct Mask(Option<InterruptState>);
impl Mask{fn new()->Self{Self(Some(state().host.disable_interrupts()))}}
impl Drop for Mask{fn drop(&mut self){state().host.restore_interrupts(self.0.take().unwrap());}}
fn mapping_stack()->Option<StackInfo>{
    if !context_ok(){return None;}
    let home=cpu();let scheduler=state().homes.current().ok()?;
    let id=scheduler.current_id();
    if id.get()==DISPATCHERS[home].load(Ordering::Acquire){
        let (base,size)=arch::smp::dispatcher_stack()?;
        return Some(StackInfo{base,size});
    }
    let i=initial()?;
    // SAFETY: only reads current admitted task TP, never dereferences it.
    if id==i.id && unsafe{context::thread_pointer()}==i.tls.thread_pointer(){
        return Some(StackInfo{base:i.stack.address() as usize,size:i.stack.bytes() as usize});
    }
    children()?.current_stack().ok()
}
fn stack_admitted()->bool{
    personality_threads::admits_current_mapping_stack(mapping_stack(),context::stack_pointer())
}
unsafe fn register_tcb(tcb:*mut c_void,task:native::TaskId)->native::Result<()>{
    // SAFETY: adapter supplies authentic retained task/TCB before runnable publication.
    unsafe{crate::application_runtime::RUNTIME.get().register_tcb(tcb,task)}
}
unsafe fn unregister_tcb(tcb:*mut c_void)->native::Result<()>{
    // SAFETY: home adapter has joined the actual departed native task off-stack.
    unsafe{crate::application_runtime::RUNTIME.get().unregister_tcb(tcb)}
}
fn terminate(_status:i32)->!{fatal()}
struct RetainedStack(&'static arch::memory::owned::OwnedMapping);
// SAFETY: exclusive authentic guarded stack, retained forever and assigned once.
unsafe impl Stack for RetainedStack{fn bounds(&self)->(usize,usize){(self.0.address() as usize,(self.0.address()+self.0.bytes()) as usize)}}
struct RetainedTls(&'static arch::personality_tls::Owner<'static>);
// SAFETY: exact linked module TLS owner, retained forever, assigned once to owner.
unsafe impl Tls for RetainedTls{fn thread_pointer(&self)->usize{self.0.thread_pointer()}}
unsafe extern "C"{
    static aluminos_libc_tcb_layout_v1:arch::personality_tls::TcbLayoutV1;
    fn aluminos_libc_publish_initial_tls_v1(tcb:*mut c_void,canary:usize)->i32;
    fn aluminos_personality_path_allocate(bytes:usize)->*mut c_void;
    fn aluminos_personality_path_free(pointer:*mut c_void);
}
fn setup()->(&'static Runtime,&'static [unsafe extern "C" fn()],&'static [unsafe extern "C" fn()]){
    let s=state();let i=initial().unwrap();let _mask=Mask::new();
    if !stack_admitted(){fatal();}
    let permissions=Permissions{read:true,write:true,execute:true};
    // SAFETY: immutable Homes authenticates each foreground caller; all shared
    // services and hooks exclude concurrent mutation explicitly, never by IRQ.
    let mut backend=require(unsafe{Backend::new(s.host,s.frames,&s.homes,
        require(AssignedComponentId::new(1)),PermissionPolicy{root:permissions,maximum_created:permissions,allow_create:true},2*1024*1024,
        Hooks{is_current_context:context_ok,entropy,wall,output,diagnostic:output,fatal})});
    // SAFETY: before publication; actual current task/dispatcher stack ownership.
    require(unsafe{backend.configure_vm(crate::personality_backend::VmAdmission{current_stack:stack_admitted,anonymous:true})});
    require(backend.install_resources(&[]));
    let backend=Box::leak(Box::new(backend));
    // SAFETY: exact linked callback ranges validated by image capture/relocation.
    let (preinit,init,fini)=unsafe{(require(s.prepared.preinit()),require(s.prepared.init()),require(s.prepared.fini()))};
    let arg=Box::leak(Box::new(*b"/bin/pthread-probe\0"));
    let argv=Box::leak(Box::new([arg.as_mut_ptr().cast::<c_char>(),ptr::null_mut()]));
    let envp=Box::leak(Box::new([ptr::null_mut::<c_char>()]));
    let streams=[Some((require(backend.empty_input()),Access::Read)),Some((require(backend.diagnostic_sink()),Access::Write)),Some((require(backend.diagnostic_sink()),Access::Write))];
    // SAFETY: authentic initialized native backend and immortal argument/fini
    // storage, exact retained allocator symbols; foreign entry is still absent.
    let runtime=Box::leak(Box::new(require(unsafe{Runtime::new(backend,Config{
        startup:Startup{argc:1,argv:argv.as_mut_ptr(),envc:0,envp:envp.as_mut_ptr()},cwd:b"/",fini,
        allocator:Allocator{allocate:aluminos_personality_path_allocate,free:aluminos_personality_path_free},
        stat:StatPolicy{volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 0, device: 1 }],principal:Principal{uid:0,gid:0},block_size:4096,read_mode:0o400,write_mode:0o200,execute_mode:0o100,diagnostic_device:2},
    },streams)})));
    require(crate::application_runtime::RUNTIME.install(runtime));
    // SAFETY: current initial task has authentic retained stack/TLS. Children
    // install matching registrations before publication and remove only on join.
    let children=unsafe{
        let assigned=require(backend.register_task(i.id,b"pthread-probe-owner",true));
        require(runtime.register_tcb(i.tls.tcb_pointer() as *mut c_void,assigned));
        let children=Box::leak(Box::new(require(personality_threads::Backend::new(s.host,s.frames,&s.homes,backend,s.prepared.tls,s.prepared.initialized(),&aluminos_libc_tcb_layout_v1,&[0,1],
            personality_threads::Hooks{context:||context_ok().then_some(()).ok_or("foreign-task-context"),entropy,register_tcb,unregister_tcb,mapping_stack,terminate_component:terminate,fatal,fatal_reason:|site|{diagnostic(format_args!("AluminOS: SMP-FOREIGN failed at {site}"));fatal()}}))));
        require(children.register_initial(i.id,i.stack,i.tls));children
    };
    CHILDREN.store(children,Ordering::Release);
    require(crate::application_runtime::THREADS.install(children));
    (runtime,preinit,init)
}
fn owner()->Exit{
    diagnostic(format_args!("AluminOS: SMP-FOREIGN stage=setup cpu={}",cpu()));
    let (runtime,preinit,init)=setup();let i=initial().unwrap();
    diagnostic(format_args!("AluminOS: SMP-FOREIGN stage=constructors"));
    // SAFETY: authentic current initial TLS and exact once-only linked startup;
    // no mask/borrow survives constructors or subsequent cooperative pthread calls.
    unsafe{
        if context::thread_pointer()!=i.tls.thread_pointer() || aluminos_libc_publish_initial_tls_v1(i.tls.tcb_pointer() as *mut c_void,i.tls.canary())!=0{fatal();}
        require(runtime.initialize(preinit,init));
        crate::smp_executor_probe::initialize(state().host,&state().homes,i.id,context_ok,fatal);
        diagnostic(format_args!("AluminOS: SMP-FOREIGN stage=pthread"));
        let report=require(aluminos_libc_thread_runtime::smp_probe::run(cpu,fatal,crate::smp_executor_probe::drive,crate::smp_executor_probe::produce,aluminos_libc_thread_runtime::smp_probe::Expected{owner:1,homes:[2,3,2,3],outcomes:[42,0,0,0],console:None}));
        for n in 0..4{diagnostic(format_args!("AluminOS: SMP-FOREIGN WORKER id={n} home={} tls={} identity={} rounds=128",report.homes[n],report.tls[n],report.identities[n]));}
    }
    PROBE_PASSED.store(true,Ordering::Release);
    Exit(0)
}
// Deliberately overlap parent preparation with the destination dispatcher reap.
// Every ticket is unique; the home snapshots it before reap and acknowledges
// only after reap returns, while the parent still retains the actual record lease.
pub(crate) fn construction_checkpoint(home:usize){
    let ticket=((CHECKPOINTS.load(Ordering::Acquire)+1)<<3)|(home as u64+1);
    CONSTRUCTION.store(ticket,Ordering::Release);
    state().domain.notify_cpu(home);
    let started=state().host.now_ns();
    while ACK.load(Ordering::Acquire)!=ticket{
        if state().host.now_ns().saturating_sub(started)>5_000_000_000{diagnostic(format_args!("AluminOS: SMP-FOREIGN construction acknowledgement timeout home={home} ticket={ticket}"));fatal();}
        core::hint::spin_loop();
    }
    CONSTRUCTION.store(0,Ordering::Release);CHECKPOINTS.fetch_add(1,Ordering::Release);
}
fn home(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames){
    home_with_primary(cpu, host, frames, None);
}
fn home_with_primary(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames,
    primary:Option<&mut crate::smp_network_probe::Primary>){
    let s=state();let started=host.now_ns();
    // SAFETY: actual fixed CPU and shared native Host; no IRQ or unwind entry.
    let scheduler=require(unsafe{Scheduler::new_on_cpu(ClockIrq::new(host),64,s.domain.clone(),cpu)});
    // SAFETY: pinned allocation is retained forever without moving its Core.
    let scheduler=Box::leak(unsafe{core::pin::Pin::into_inner_unchecked(scheduler)});
    require(s.homes.install(scheduler));
    DISPATCHERS[cpu].store(scheduler.current_id().get(),Ordering::Release);
    READY.fetch_or(1<<cpu,Ordering::Release);
    while READY.load(Ordering::Acquire)!=15{if host.now_ns()-started>5_000_000_000{fatal();}core::hint::spin_loop();}
    if cpu==0 {diagnostic(format_args!("AluminOS: SMP ONLINE cpus={} mask={:#x}",s.homes.cpu_count(),READY.load(Ordering::Acquire)));}
    if !crate::smp_network_probe::exercise(cpu, host, frames, primary, scheduler) { fatal(); }
    let started = host.now_ns();
    let mut owner_handle=None;
    if cpu==1{
        let _mask=Mask::new();
        if !stack_admitted(){fatal();}
        let identity=require(scheduler.prepare_thread());
        let stack=Box::leak(Box::new(require(host.map_owned(require(frames.allocate(4096,1)),arch::memory::owned::Layout::Guarded))));
        let (bottom,top)=RetainedStack(stack).bounds();let mut random=[0u8;8];require(entropy(&mut random));
        let thread=require(arch::personality_tls::InitialThread::new(require(i32::try_from(identity.id().get())),bottom,top,4096,usize::from_le_bytes(random)));
        // SAFETY: new exclusive TLS backing for authentic prepared owner, exact
        // linked metadata/helper and secure entropy; allocator services are locked.
        let tls=Box::leak(Box::new(require(unsafe{arch::personality_tls::Owner::construct(frames,s.prepared.tls,s.prepared.initialized(),&aluminos_libc_tcb_layout_v1,thread)})));
        INITIAL.store(Box::leak(Box::new(Initial{id:identity.id(),stack,tls})),Ordering::Release);
        owner_handle=Some(require(scheduler.spawn_prepared(identity,Box::new(RetainedStack(stack)),Box::new(RetainedTls(tls)),Task::new(|_|owner()))));
    }
    loop{
        let observed=s.domain.epoch(cpu);
        let construction=CONSTRUCTION.load(Ordering::Acquire);
        if cpu>=2{if let Some(children)=children(){require(children.drain_ready());}}
        let result=require(scheduler.run(1));
        if cpu>=2{if let Some(children)=children(){REAPED.fetch_add(require(children.reap()) as u64,Ordering::Release);}}
        if construction!=0 && construction&7==cpu as u64+1 && CONSTRUCTION.load(Ordering::Acquire)==construction{
            ACK.store(construction,Ordering::Release);
        }
        if let Some(handle)=owner_handle.as_mut(){
            if let Some(exit)=require(scheduler.try_join(handle)){
                if exit!=Exit(0){fatal();}
                owner_handle=None;
                OWNER_RETURNED.store(true,Ordering::Release);
                for home in 0..s.homes.cpu_count() {s.domain.notify_cpu(home);}
            }
        }
        if OWNER_RETURNED.load(Ordering::Acquire)&&REAPED.load(Ordering::Acquire)==4{break;}
        if cpu==0{require(host.dispatch());}
        else if let aluminos_scheduler::RunResult::Idle{next_deadline}=result{require(arch::smp::idle(host,&s.domain,observed,next_deadline,None));}
        if host.now_ns().saturating_sub(started)>30_000_000_000{diagnostic(format_args!("AluminOS: SMP-FOREIGN timeout cpu={cpu} reaped={}",REAPED.load(Ordering::Acquire)));fatal();}
    }
    FINISHED.fetch_or(1<<cpu,Ordering::Release);
    if cpu!=0{arch::smp::notify_cpu(0);}
}
/// # Safety
/// Authentic pre-release MP capability and permanent native Host/Frames, fresh
/// validated immutable C++ image, trusted boot time and exclusive console owner.
/// No libc activation or foreign task already exists. Never returns/reclaims.
pub(crate) unsafe fn run(prepared:arch::smp::Prepared,host:&'static BootstrapHost,frames:&'static Frames,
    image:arch::cxx_image::Prepared,config:&crate::boot_https::Config,network:crate::net_device::NativeNet,inputs:alloc::vec::Vec<crate::input_device::NativeInput>,display:Box<dyn aluminos_display::Display>,console:board::Console,psci:Psci)->!{
    // SAFETY: before MP release/foreign access, exact validated image, once only.
    require(unsafe{image.resolve_once()});
    let domain=require(WaitDomain::new(256,4,Arc::new(Wake)));
    // SAFETY: admitted fixed foreground identity; bounded assembly IRQs never
    // invoke this service, and all installed schedulers remain permanently pinned.
    let homes=require(unsafe{Homes::new(domain.clone(),64,arch::runtime::current_cpu_index)});
    let clock=require(board::network::SystemClock::start(require(config.unix_seconds(0)),host,frames).ok_or("clock"));
    STATE.store(Box::leak(Box::new(State{host,frames,prepared:Box::leak(Box::new(image)),homes,domain,clock,console:spin::Mutex::new(console),psci})),Ordering::Release);
    require(crate::smp_network_probe::initialize(network, config));
    let mut primary = require(crate::smp_network_probe::Primary::new(host, inputs, display));
    diagnostic(format_args!("AluminOS: SMP BEGIN cpus=4"));
    // SAFETY: no mappings mutate until all AP root acknowledgements; CPU0
    // retains device Runtime, APs enter only shared native services/home tasks.
    let running=require(unsafe{prepared.start_host(host,home)});
    home_with_primary(0,host,frames,Some(&mut primary));
    require(running.finish(&mut *state().console.lock()));
    if !PROBE_PASSED.load(Ordering::Acquire)||FINISHED.load(Ordering::Acquire)!=15||CHECKPOINTS.load(Ordering::Acquire)!=4{
        diagnostic(format_args!("AluminOS: SMP-FOREIGN incomplete probe={} finished={} construction={}",PROBE_PASSED.load(Ordering::Acquire),FINISHED.load(Ordering::Acquire),CHECKPOINTS.load(Ordering::Acquire)));fatal();
    }
    diagnostic(format_args!("AluminOS: SMP-FOREIGN CONSTRUCTION leases=4 peer-reap=skipped"));
    crate::smp_executor_probe::finish();
    diagnostic(format_args!("AluminOS: SMP-PTHREAD PASS affinity=fixed tls=isolated joins=complete"));
    diagnostic(format_args!("AluminOS: SMP-FOREIGN PASS owner=1 workers=2,3 archives=unchanged"));
    diagnostic(format_args!("AluminOS: DISPLAY ready width=1024 height=768"));
    diagnostic(format_args!("AluminOS: TEST PASS"));state().console.lock().drain().ok();board::exit(true,psci)
}
