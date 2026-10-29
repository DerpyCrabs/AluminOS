//! Actual personality owner tables over authentic ARM memory services (ADR0116).
use alloc::boxed::Box;
use core::{ffi::{c_char, c_void}, ptr::{self, NonNull}, sync::atomic::{AtomicI32, AtomicU64, Ordering}};
use aluminos_libc_native_runtime::activation::{Runtime, Config, Startup, Allocator, StatPolicy, Principal};
use aluminos_native_services::*;
use crate::{frame_owner::{Frames, Pages}, personality_backend::NativeMapping, smp_frames::{barrier, ROUNDS}};
use super::{memory::{host::HostMappings, owned::{Access, Layout}}, smp_probe::{self, Access as Probe}};
struct Mask(Option<aluminos_acpi::host::InterruptState>);
impl Mask { fn new() -> Self { Self(Some(crate::acpi_host::disable_mask())) } }
impl Drop for Mask {
    fn drop(&mut self) { if crate::acpi_host::restore_mask(self.0.take().unwrap()).is_err() { fail(); } }
}
fn fail() -> ! { crate::component_runtime::fatal("SMP personality memory") }
fn cpu() -> usize { super::irq_local::current().and_then(|c| c.index()).unwrap_or_else(|_| fail()) }
struct PageOwner { pages: Option<Pages<'static>>, bytes: usize }
// SAFETY: owns zeroed, exclusive Frames backing with its permanent mapped alias.
// No Rust byte reference is retained; Drop masks locally and releases exact lease.
unsafe impl PageLease for PageOwner {
    fn base(&self) -> NonNull<u8> { NonNull::new(self.pages.as_ref().unwrap().address() as *mut u8).unwrap() }
    fn bytes(&self) -> usize { self.bytes }
}
impl Drop for PageOwner {
    fn drop(&mut self) { let _mask = Mask::new(); drop(self.pages.take()); }
}
struct Backend { frames: &'static Frames, mappings: &'static HostMappings }
static RETIRED: spin::Mutex<[Option<Pages<'static>>; 4]> = spin::Mutex::new([const { None }; 4]);
// SAFETY: only admitted real CPUs; actual shared frame/table services and local
// masks. All associated owners are Send. Unsupported nonmemory operations cannot
// manufacture capabilities or scheduler results. No foreign callbacks/reentry.
unsafe impl NativeServices for Backend {
    type Mask<'a> = Mask;
    fn mask(&self) -> Mask { Mask::new() }
    fn is_current_context(&self) -> bool { super::irq_local::current().is_ok() }
    fn current_cpu(&self) -> Option<usize> { super::irq_local::current().ok()?.index().ok() }
    type Pages = PageOwner;
    type Mapping = NativeMapping;
    type OwnedFile = ();
    type Directory = ();
    fn allocate_pages(&self, count: usize) -> Result<PageOwner> { self.allocate_aligned_pages(count, 1) }
    fn allocate_aligned_pages(&self, count: usize, alignment: usize) -> Result<PageOwner> {
        let bytes = count.checked_mul(4096).ok_or(Error::Overflow)?;
        let pages = self.frames.allocate(count as u64, alignment as u64).map_err(|_| Error::Exhausted)?;
        Ok(PageOwner { pages: Some(pages), bytes })
    }
    fn map_zeroed(&self, count: usize, access: MappingAccess) -> Result<NativeMapping> {
        let pages = self.frames.allocate_view(count as u64).map_err(|_| Error::Exhausted)?;
        let mut owner = self.mappings.map(pages, Layout::Plain).map_err(|_| Error::Io)?;
        if access == MappingAccess::ReadOnly { self.mappings.protect(&mut owner, Access::ReadOnly).map_err(|_| Error::Io)?; }
        Ok(NativeMapping::new(owner))
    }
    fn protect_mapping(&self, owner: &mut NativeMapping, access: MappingAccess) -> Result<()> {
        self.mappings.protect(owner.owner_mut(), match access { MappingAccess::ReadOnly => Access::ReadOnly, MappingAccess::ReadWrite => Access::ReadWrite }).map_err(|_| Error::Io)
    }
    fn release_mapping(&self, owner: NativeMapping) -> Result<()> {
        let pages = self.mappings.unmap(owner.into_owner()).map_err(|_| Error::Io)?;
        let mut retired = RETIRED.lock();
        if retired[cpu()].is_some() { fail(); }
        retired[cpu()] = Some(pages);
        Ok(())
    }
    fn map_file(&self, _: &(), _: u64, _: usize, _: MappingAccess, _: FileView) -> Result<NativeMapping> { Err(Error::Unsupported) }
    fn relative_open(&self, _: &(), _: &[u8], _: OpenOptions) -> Result<()> { Err(Error::Unsupported) }
    fn snapshot_directory(&self, _: &()) -> Result<()> { Err(Error::Unsupported) }
    fn open(&self, _: &[u8], _: OpenOptions) -> Result<()> { Err(Error::Unsupported) }
    fn read_at(&self, _: &(), _: u64, _: &mut [u8]) -> Result<usize> { Err(Error::Unsupported) }
    fn write(&self, _: &(), _: WritePosition, _: &[u8]) -> Result<WriteResult> { Err(Error::Unsupported) }
    fn metadata(&self, _: &()) -> Result<Metadata> { Err(Error::Unsupported) }
    fn path_metadata(&self, _: &[u8], _: bool) -> Result<Metadata> { Err(Error::Unsupported) }
    fn relative_metadata(&self, _: &(), _: &[u8], _: bool) -> Result<Metadata> { Err(Error::Unsupported) }
    fn file_path(&self, _: &(), _: &mut [u8]) -> Result<usize> { Err(Error::Unsupported) }
    fn is_terminal(&self, _: &()) -> Result<bool> { Err(Error::Unsupported) }
    fn clock(&self, _: Clock) -> Result<Timestamp> { Err(Error::Unsupported) }
    fn entropy(&self, _: &mut [u8]) -> Result<()> { Err(Error::Unsupported) }
    fn component_id(&self) -> ComponentId { fail() }
    fn task_id(&self) -> TaskId { fail() }
    fn task_name(&self, _: TaskId, _: &mut [u8]) -> Result<usize> { Err(Error::Unsupported) }
    fn diagnostic(&self, _: &[u8]) { fail() }
    fn fatal(&self) -> ! { fail() }
    fn compare_park(&self, word: &AtomicI32, expected: i32, _: Option<Duration>) -> Result<()> {
        if super::irq_local::current().unwrap().depth().unwrap() != 0 { fail(); }
        if word.load(Ordering::Acquire) != expected { Err(Error::CompareMismatch) } else { Err(Error::Unsupported) }
    }
    fn wake(&self, _: &AtomicI32, _: Wake) -> Result<()> {
        if super::irq_local::current().unwrap().depth().unwrap() != 0 { fail(); }
        Err(Error::Unsupported)
    }
    fn yield_now(&self) { fail() }
    fn exit_task(&self) -> ! { fail() }
}
type Personality = Runtime<Backend, 4, 16, 8>;
static PERSONALITY: spin::Mutex<Option<&'static Personality>> = spin::Mutex::new(None);
static ANON: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static VIEW: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static DONE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static FAULTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static ELAPSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static INITIAL_UMASK: AtomicU64 = AtomicU64::new(0);
unsafe extern "C" fn no_allocate(_: usize) -> *mut c_void { fail() }
unsafe extern "C" fn no_free(_: *mut c_void) { fail() }
pub(crate) fn initialize(frames: &'static Frames, mappings: &'static HostMappings) -> Result<()> {
    fn transferable<T: Send>() {}
    transferable::<PageOwner>(); transferable::<NativeMapping>();
    let backend = Box::leak(Box::new(Backend { frames, mappings }));
    let argv = Box::leak(Box::new([ptr::null_mut::<c_char>()]));
    let envp = Box::leak(Box::new([ptr::null_mut::<c_char>()]));
    let config = Config {
        startup: Startup { argc: 0, argv: argv.as_mut_ptr(), envc: 0, envp: envp.as_mut_ptr() }, cwd: b"/", fini: &[],
        allocator: Allocator { allocate: no_allocate, free: no_free },
        stat: StatPolicy { storage: 0, device: 0, principal: Principal { uid: 0, gid: 0 }, block_size: 4096,
            read_mode: 0o444, write_mode: 0o222, execute_mode: 0o111, diagnostic_device: 0 },
    };
    // SAFETY: writable immortal terminated vectors; fixed terminal bridge; backend
    // authenticates admitted CPUs and owns shared real native memory services.
    let runtime = unsafe { Personality::new(backend, config, [None, None, None]) }?;
    *PERSONALITY.lock() = Some(Box::leak(Box::new(runtime)));
    Ok(())
}
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> core::result::Result<(), &'static str> {
    let runtime = PERSONALITY.lock().ok_or("personality absent")?;
    let start = ticks();
    for round in 0..ROUNDS {
        let phase = 44 * ROUNDS + 8 * round;
        let mut anon = ptr::null_mut(); let mut view = ptr::null_mut(); let mut old_mask = 0;
        // SAFETY: exclusive stack outputs; actual unique native allocations.
        unsafe {
            if runtime.anon_allocate(4097, &mut anon) != 0 || runtime.vm_map(ptr::null_mut(), 4096, 3, 0x22, -1, 0, &mut view) != 0
                || runtime.umask(0o22, &mut old_mask) != 0 { return Err("personality allocation/state"); }
        }
        if old_mask == 0 { INITIAL_UMASK.fetch_add(1, Ordering::Release); }
        else if old_mask != 0o22 { return Err("personality State mutation"); }
        ANON[id].store(anon as u64, Ordering::Release); VIEW[id].store(view as u64, Ordering::Release);
        barrier(id, phase + 1, ticks, frequency)?;
        for peer in 0..4 {
            // SAFETY: all published owners remain live; no writer in this phase.
            unsafe {
                if smp_probe::access(ANON[peer].load(Ordering::Acquire) + 4096, None)? != Probe::Read(0)
                    || smp_probe::access(VIEW[peer].load(Ordering::Acquire), None)? != Probe::Read(0) { return Err("personality zero publication"); }
            }
        }
        barrier(id, phase + 2, ticks, frequency)?;
        // SAFETY: all readers quiesced; only this owner changes its permissions.
        unsafe {
            if runtime.vm_protect(view, 4096, 1) != 0 || smp_probe::access(view as u64, Some(1))? != Probe::PermissionFault {
                return Err("personality read-only");
            }
        }
        barrier(id, phase + 3, ticks, frequency)?;
        let peer = (id + 1) % 4;
        let peer_view = VIEW[peer].load(Ordering::Acquire) as *mut c_void;
        let peer_anon = ANON[peer].load(Ordering::Acquire) as *mut c_void;
        // SAFETY: ownership handed to neighbor after the barrier; no peer accesses.
        unsafe {
            if runtime.vm_protect(peer_view, 4096, 3) != 0 || smp_probe::access(peer_view as u64, Some((peer + 1) as u8))? != Probe::Written {
                return Err("personality peer protect");
            }
        }
        barrier(id, phase + 4, ticks, frequency)?;
        // SAFETY: writers finished; atomic references exist only inside mismatch/
        // unsupported wake calls. Their real pin scopes end before retirement.
        unsafe {
            if runtime.futex_wait(anon.cast(), -1, ptr::null()) != 11 || runtime.futex_wake(anon.cast(), false) != 95
                || runtime.futex_wait(view.cast(), -1, ptr::null()) != 11 || runtime.futex_wake(view.cast(), true) != 95 {
                return Err("personality wait/wake pin cleanup");
            }
        }
        barrier(id, phase + 5, ticks, frequency)?;
        // SAFETY: all users and pins finished; exact neighbor owners are retired.
        unsafe {
            if runtime.anon_free(peer_anon, 8192) != 22 || runtime.vm_unmap(peer_view, 8192) != 22
                || runtime.anon_free(peer_anon, 4097) != 0 || runtime.vm_unmap(peer_view, 4096) != 0 {
                return Err("personality exact peer retirement");
            }
        }
        barrier(id, phase + 6, ticks, frequency)?;
        for address in &VIEW {
            // SAFETY: native backend retains all retired backing; no VA/frame
            // reuse occurs until every CPU has probed every revoked mapping.
            if unsafe { smp_probe::access(address.load(Ordering::Acquire), None)? } != Probe::TranslationFault { return Err("personality retired view accessible"); }
            FAULTS[id].fetch_add(1, Ordering::Release);
        }
        barrier(id, phase + 7, ticks, frequency)?;
        { let _mask = Mask::new(); let pages = RETIRED.lock()[id].take().ok_or("personality retained backing absent")?; drop(pages); }
        DONE[id].fetch_add(1, Ordering::Release);
        barrier(id, phase + 8, ticks, frequency)?;
    }
    ELAPSED[id].store(ticks().wrapping_sub(start), Ordering::Release);
    Ok(())
}
pub(crate) fn elapsed(id: usize) -> u64 { ELAPSED[id].load(Ordering::Acquire) }
pub(crate) fn finish() -> bool {
    INITIAL_UMASK.load(Ordering::Acquire) == 1 && RETIRED.lock().iter().all(Option::is_none)
        && (0..4).all(|id| DONE[id].load(Ordering::Acquire) == ROUNDS && FAULTS[id].load(Ordering::Acquire) == 4 * ROUNDS)
}
