//! Actual personality owner tables over authentic ARM memory services (ADR0116).
use alloc::boxed::Box;
use core::{ffi::{c_char, c_void}, ptr::{self, NonNull}, sync::atomic::{AtomicI32, AtomicU64, Ordering}};
use aluminos_libc_native_runtime::activation::{Runtime, Config, Startup, Allocator, StatPolicy, Principal};
use aluminos_native_services::*;
use crate::{frame_owner::{Frames, Pages}, personality_backend::NativeMapping, arch::smp_frames::{barrier, ROUNDS}};
use super::{memory::{host::HostMappings, owned::{Access, Layout}}, smp_probe::{self, Access as Probe}};
use super::memory::owned::{OwnedReservation, RetiredReservation};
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
struct ReservationOwner(OwnedReservation);
// SAFETY: authentic affine native owner. Queries reflect published extents;
// vacant VA is inaccessible and Drop retains all outstanding native resources.
unsafe impl ReservationLease for ReservationOwner {
    fn base(&self) -> NonNull<u8> { NonNull::new(self.0.address() as *mut u8).unwrap() }
    fn bytes(&self) -> usize { self.0.bytes() as usize }
    fn committed(&self, offset: usize, bytes: usize) -> bool { self.0.contains_committed(offset as u64, bytes as u64) }
    fn vacant(&self, offset: usize, bytes: usize) -> bool { self.0.can_commit(offset as u64, bytes as u64) }
}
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
    type Reservation = ReservationOwner;
    fn reserve_address_space(&self, bytes: usize, alignment: usize) -> Result<ReservationOwner> {
        self.mappings.reserve(bytes as u64, alignment as u64).map(ReservationOwner).map_err(|_| Error::Exhausted)
    }
    fn prepare_commit_metadata(&self, owner: &mut ReservationOwner, offset: usize, bytes: usize) -> Result<()> {
        owner.0.prepare_commit(offset as u64, bytes as u64).map_err(|_| Error::Exhausted)
    }
    fn prepare_commit_pages(&self, count: usize) -> Result<PageOwner> {
        let id = cpu();
        if COMMIT_FAIL.fetch_and(!(1 << id), Ordering::AcqRel) & (1 << id) != 0 { return Err(Error::Exhausted); }
        let address = COMMIT_PROBE[id].swap(0, Ordering::AcqRel);
        if address != 0 {
            if super::irq_local::current().unwrap().depth().unwrap() != 0 { fail(); }
            let runtime = PERSONALITY.lock().unwrap();
            // SAFETY: test retains this committed word and exact reservation;
            // preparation must permit wake but reject retirement of its owner.
            unsafe {
                if runtime.futex_wake(address as *mut i32, false) != 95
                    || runtime.anon_release(address as *mut c_void, 65536) != 16 { fail(); }
            }
        }
        let _mask = Mask::new(); self.allocate_pages(count)
    }
    fn commit_address_space(&self, owner: &mut ReservationOwner, offset: usize, mut pages: PageOwner) -> Result<()> {
        let _mask = Mask::new();
        let pages = pages.pages.take().ok_or(Error::Io)?;
        self.mappings.commit(&mut owner.0, offset as u64, pages).map_err(|_| Error::Io)
    }
    fn release_address_space(&self, owner: ReservationOwner) -> Result<()> {
        let _mask = Mask::new();
        let retired = self.mappings.retire(owner.0).map_err(|_| Error::Io)?;
        let mut retained = RESERVED_RETIRED.lock();
        if retained[cpu()].is_some() { fail(); }
        retained[cpu()] = Some(retired); Ok(())
    }
    type Mapping = NativeMapping;
    type OwnedFile = ();
    type Directory = ();
    fn allocate_pages(&self, count: usize) -> Result<PageOwner> { self.allocate_aligned_pages(count, 1) }
    fn allocate_aligned_pages(&self, count: usize, alignment: usize) -> Result<PageOwner> {
        if cpu() == 1 && PREPARATION.compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            // A peer must pin/wake an existing owner while this private backing
            // is still being prepared. Bounded failure catches the old lock scope.
            let clock = super::time::CounterReader::for_current().map_err(|_| Error::Io)?;
            let start = clock.now_ticks().map_err(|_| Error::Io)?;
            while PREPARATION.load(Ordering::Acquire) != 3 {
                if clock.now_ticks().map_err(|_| Error::Io)?.wrapping_sub(start) > clock.frequency() * 5 { fail(); }
                core::hint::spin_loop();
            }
        }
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
    fn wake(&self, _: &AtomicI32, _: Wake) -> Result<usize> {
        if super::irq_local::current().unwrap().depth().unwrap() != 0 { fail(); }
        let address = PIN_RELEASE[cpu()].swap(0, Ordering::AcqRel);
        if address != 0 {
            let runtime = PERSONALITY.lock().unwrap();
            // SAFETY: exact retained test reservation. The active wake pin must
            // reject release before any mapping or backing can be retired.
            if unsafe { runtime.anon_release(address as *mut c_void, 65536) } != 16 { fail(); }
        }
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
static PREPARATION: AtomicU64 = AtomicU64::new(0);
static NATIVE: spin::Mutex<Option<(&'static Frames, &'static HostMappings)>> = spin::Mutex::new(None);
static RESERVED: spin::Mutex<[Option<OwnedReservation>; 4]> = spin::Mutex::new([const { None }; 4]);
static RESERVED_RETIRED: spin::Mutex<[Option<RetiredReservation>; 4]> = spin::Mutex::new([const { None }; 4]);
static RESERVED_DONE: AtomicU64 = AtomicU64::new(0);
static COMMIT_FAIL: AtomicU64 = AtomicU64::new(0);
static COMMIT_PROBE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static PIN_RELEASE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static RUNTIME_RESERVED_DONE: AtomicU64 = AtomicU64::new(0);
extern "C" fn no_allocate(_: usize) -> *mut c_void { fail() }
extern "C" fn no_free(_: *mut c_void) { fail() }
pub(crate) fn initialize(frames: &'static Frames, mappings: &'static HostMappings) -> Result<()> {
    fn transferable<T: Send>() {}
    transferable::<PageOwner>(); transferable::<NativeMapping>();
    let backend = Box::leak(Box::new(Backend { frames, mappings }));
    let argv = Box::leak(Box::new([ptr::null_mut::<c_char>()]));
    let envp = Box::leak(Box::new([ptr::null_mut::<c_char>()]));
    let config = Config {
        startup: Startup { argc: 0, argv: argv.as_mut_ptr(), envc: 0, envp: envp.as_mut_ptr() }, cwd: b"/", fini: &[],
        allocator: Allocator { allocate: no_allocate, free: no_free },
        stat: StatPolicy { volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 0, device: 1 }], principal: Principal { uid: 0, gid: 0 }, block_size: 4096,
            read_mode: 0o444, write_mode: 0o222, execute_mode: 0o111, diagnostic_device: 0 },
    };
    // SAFETY: writable immortal terminated vectors; fixed terminal bridge; backend
    // authenticates admitted CPUs and owns shared real native memory services.
    let runtime = unsafe { Personality::new(backend, config, [None, None, None]) }?;
    *PERSONALITY.lock() = Some(Box::leak(Box::new(runtime)));
    *NATIVE.lock() = Some((frames, mappings));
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
    preparation_overlap(runtime, id, ticks, frequency)?;
    reservation_exercise(id, ticks, frequency)?;
    runtime_reservations(runtime, id, ticks, frequency)?;
    ELAPSED[id].store(ticks().wrapping_sub(start), Ordering::Release);
    Ok(())
}
fn preparation_overlap(runtime: &Personality, id: usize, ticks: fn() -> u64, frequency: u64) -> core::result::Result<(), &'static str> {
    let phase = 52 * ROUNDS;
    let mut owner = ptr::null_mut();
    if id == 0 {
        // SAFETY: exclusive output; published zeroed native owner remains live
        // until all CPUs finish the overlap check below.
        if unsafe { runtime.anon_allocate(4096, &mut owner) } != 0 { return Err("overlap owner allocation"); }
    }
    barrier(id, phase + 1, ticks, frequency)?;
    if id == 1 {
        PREPARATION.store(1, Ordering::Release);
        // SAFETY: exclusive output; the backend waits for the peer's unrelated
        // wake before creating and publishing this new owner.
        if unsafe { runtime.anon_allocate(4096, &mut owner) } != 0 { return Err("overlap pending allocation"); }
    } else if id == 0 {
        let start = ticks();
        while PREPARATION.load(Ordering::Acquire) != 2 {
            if ticks().wrapping_sub(start) > frequency * 5 { return Err("overlap preparation timeout"); }
            core::hint::spin_loop();
        }
        // SAFETY: this CPU's zeroed aligned word is live and has no writer;
        // the synchronous wake ends its scoped pin before retirement.
        if unsafe { runtime.futex_wake(owner.cast(), false) } != 95 { return Err("overlap peer wake"); }
        PREPARATION.store(3, Ordering::Release);
    }
    barrier(id, phase + 2, ticks, frequency)?;
    if id < 2 {
        // SAFETY: peer access and pins have quiesced; exact exclusive owner.
        if unsafe { runtime.anon_free(owner, 4096) } != 0 { return Err("overlap retirement"); }
    }
    barrier(id, phase + 3, ticks, frequency)
}
pub(crate) fn elapsed(id: usize) -> u64 { ELAPSED[id].load(Ordering::Acquire) }
fn runtime_reservations(runtime: &Personality, id: usize, ticks: fn() -> u64, frequency: u64) -> core::result::Result<(), &'static str> {
    let mut pointer = ptr::null_mut();
    // SAFETY: private output and authentic reservation. Only successful committed
    // words are passed to wake; hole calls must fail before dereference. The
    // backend keeps retired backing until all CPU translation-fault checks end.
    unsafe {
        if runtime.anon_reserve(65536, 65536, &mut pointer) != 0 { return Err("runtime reserve"); }
        let base = pointer as usize;
        if runtime.futex_wake(pointer.cast(), false) != 22 || runtime.anon_commit(pointer, 4096) != 0
            || runtime.anon_commit(pointer, 4096) != 22 { return Err("runtime hole/first commit"); }
        let next = (base + 4096) as *mut c_void;
        COMMIT_FAIL.fetch_or(1 << id, Ordering::AcqRel);
        if runtime.anon_commit(next, 4096) != 12 || runtime.futex_wake(next.cast(), false) != 22 {
            return Err("runtime failed commit preserves hole");
        }
        COMMIT_PROBE[id].store(base as u64, Ordering::Release);
        if runtime.anon_commit(next, 4096) != 0 { return Err("runtime commit retry"); }
        PIN_RELEASE[id].store(base as u64, Ordering::Release);
        if runtime.futex_wake(pointer.cast(), false) != 95 || runtime.futex_wait(next.cast(), -1, ptr::null()) != 11
            || runtime.anon_release(pointer, 4096) != 22 || runtime.anon_release(pointer, 65536) != 0 {
            return Err("runtime reservation pins/retirement");
        }
    }
    ANON[id].store(pointer as u64, Ordering::Release);
    let phase = 52 * ROUNDS + 8;
    barrier(id, phase + 1, ticks, frequency)?;
    for address in &ANON {
        // SAFETY: all reservations revoked; backing retained, no VA reuse until
        // every peer verifies that committed addresses have become inaccessible.
        if unsafe { smp_probe::access(address.load(Ordering::Acquire), None)? } != Probe::TranslationFault {
            return Err("runtime retired reservation accessible");
        }
    }
    barrier(id, phase + 2, ticks, frequency)?;
    { let _mask = Mask::new(); RESERVED_RETIRED.lock()[id].take().ok_or("runtime retired backing absent")?.release(); }
    RUNTIME_RESERVED_DONE.fetch_add(1, Ordering::Release);
    barrier(id, phase + 3, ticks, frequency)
}
fn reservation_exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> core::result::Result<(), &'static str> {
    const SPAN: u64 = 256 * 1024 * 1024;
    let (frames, mappings) = NATIVE.lock().ok_or("reservation native services absent")?;
    let mut owner = mappings.reserve(SPAN, SPAN).map_err(|_| "native reserve")?;
    if owner.address() % SPAN != 0 || owner.bytes() != SPAN || owner.committed_bytes() != 0
        || owner.contains_committed(0, 4) { return Err("empty reservation contract"); }
    let address = owner.address();
    // SAFETY: privately reserved VA has no backing or references; guarded probe
    // authenticates the expected synchronous translation fault on this CPU.
    if unsafe { smp_probe::access(address, None)? } != Probe::TranslationFault { return Err("empty reservation accessible"); }
    {
        let _mask = Mask::new();
        // Physical exhaustion precedes commitment and cannot poison the owner.
        if frames.allocate(frames.availability().1 + 1, 1).is_ok() { return Err("reservation exhaustion accepted"); }
        let first = frames.allocate(16, 1).map_err(|_| "commit first backing")?;
        mappings.commit(&mut owner, 0, first).map_err(|_| "commit first")?;
        for offset in [0, 1, SPAN] {
            let invalid = frames.allocate(1, 1).map_err(|_| "rejected commit backing")?;
            if mappings.commit(&mut owner, offset, invalid).is_ok() { return Err("invalid commit accepted"); }
        }
        let last = frames.allocate(1, 1).map_err(|_| "commit last backing")?;
        mappings.commit(&mut owner, SPAN - 4096, last).map_err(|_| "commit after rejection")?;
    }
    if owner.committed_bytes() != 17 * 4096 || !owner.contains_committed(0, 65536)
        || !owner.contains_committed(SPAN - 4096, 4096) || owner.contains_committed(65536, 4)
        || owner.contains_committed(65535, 4) { return Err("committed coverage"); }
    ANON[id].store(address, Ordering::Release);
    RESERVED.lock()[id] = Some(owner);
    let phase = 52 * ROUNDS + 3;
    barrier(id, phase + 1, ticks, frequency)?;
    for slot in &ANON {
        let base = slot.load(Ordering::Acquire);
        // SAFETY: all affine owners are retained; this phase has only reads.
        // Holes have no references/backing; guarded probes may fault there.
        unsafe {
            if smp_probe::access(base, None)? != Probe::Read(0)
                || smp_probe::access(base + 65535, None)? != Probe::Read(0)
                || smp_probe::access(base + SPAN - 1, None)? != Probe::Read(0)
                || smp_probe::access(base + 65536, None)? != Probe::TranslationFault {
                return Err("peer committed zero/hole");
            }
        }
    }
    barrier(id, phase + 2, ticks, frequency)?;
    let peer = (id + 1) % 4;
    let owner = RESERVED.lock()[peer].take().ok_or("peer reservation absent")?;
    let retired = mappings.retire(owner).map_err(|_| "peer reservation retirement")?;
    RESERVED_RETIRED.lock()[id] = Some(retired);
    barrier(id, phase + 3, ticks, frequency)?;
    for slot in &ANON {
        let base = slot.load(Ordering::Acquire);
        // SAFETY: all accesses quiesced before retirement; physical backing is
        // retained and nobody allocates/reuses VA until every fault check ends.
        unsafe {
            if smp_probe::access(base, None)? != Probe::TranslationFault
                || smp_probe::access(base + SPAN - 4096, None)? != Probe::TranslationFault {
                return Err("retired commitment accessible");
            }
        }
    }
    barrier(id, phase + 4, ticks, frequency)?;
    {
        let _mask = Mask::new();
        let retired = RESERVED_RETIRED.lock()[id].take().ok_or("retired reservation absent")?;
        retired.release();
    }
    RESERVED_DONE.fetch_add(1, Ordering::Release);
    barrier(id, phase + 5, ticks, frequency)
}
pub(crate) fn finish() -> bool {
    let Some(runtime)=PERSONALITY.lock().take() else { return false; };
    // SAFETY: all four workers returned, the diagnostic runtime has been
    // detached, and no subsequent task can enter it. There are no finalizers.
    if unsafe {runtime.retire_files_on_exit()}.is_err() {return false;}
    INITIAL_UMASK.load(Ordering::Acquire) == 1 && PREPARATION.load(Ordering::Acquire) == 3
        && RESERVED_DONE.load(Ordering::Acquire) == 4 && RESERVED.lock().iter().all(Option::is_none)
        && RUNTIME_RESERVED_DONE.load(Ordering::Acquire) == 4
        && RESERVED_RETIRED.lock().iter().all(Option::is_none) && RETIRED.lock().iter().all(Option::is_none)
        && (0..4).all(|id| DONE[id].load(Ordering::Acquire) == ROUNDS && FAULTS[id].load(Ordering::Acquire) == 4 * ROUNDS)
}
