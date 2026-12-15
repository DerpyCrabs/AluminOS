//! Safe Rust bridge to formally verified freestanding DerpL kernel modules.
//!
//! All `unsafe` FFI declarations and `extern "C"` trampolines are isolated here
//! so kernel consumers (e.g. `win64_sysinfo_fs`) remain `#![forbid(unsafe_code)]`.

#[allow(dead_code, non_camel_case_types)]
mod scheduler_sync_ffi {
    include!(concat!(env!("OUT_DIR"), "/scheduler_sync_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
pub(crate) mod win64_net_io_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_net_io_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod page_cache_ffi {
    include!(concat!(env!("OUT_DIR"), "/page_cache_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod va_folio_ffi {
    include!(concat!(env!("OUT_DIR"), "/va_folio_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_pipes_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_pipes_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod dma_rings_ffi {
    include!(concat!(env!("OUT_DIR"), "/dma_rings_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod vfs_journal_ffi {
    include!(concat!(env!("OUT_DIR"), "/vfs_journal_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod gpu_fence_ffi {
    include!(concat!(env!("OUT_DIR"), "/gpu_fence_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_window_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_window_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod mem_frames_ffi {
    include!(concat!(env!("OUT_DIR"), "/mem_frames_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_audio_ring_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_audio_ring_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod wifi_station_ffi {
    include!(concat!(env!("OUT_DIR"), "/wifi_station_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_sync_objects_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_sync_objects_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_jobs_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_jobs_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod intel_mem_ffi {
    include!(concat!(env!("OUT_DIR"), "/intel_mem_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod browser_session_ffi {
    include!(concat!(env!("OUT_DIR"), "/browser_session_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_registry_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_registry_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_heap_slab_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_heap_slab_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod usb_xhci_ffi {
    include!(concat!(env!("OUT_DIR"), "/usb_xhci_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod ext4_extent_ffi {
    include!(concat!(env!("OUT_DIR"), "/ext4_extent_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod tcp_state_ffi {
    include!(concat!(env!("OUT_DIR"), "/tcp_state_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod smp_homes_ffi {
    include!(concat!(env!("OUT_DIR"), "/smp_homes_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod nvidia_channel_ffi {
    include!(concat!(env!("OUT_DIR"), "/nvidia_channel_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod linux_proc_fds_ffi {
    include!(concat!(env!("OUT_DIR"), "/linux_proc_fds_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_tls_fls_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_tls_fls_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_user_objects_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_user_objects_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_sync_timers_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_sync_timers_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_scm_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_scm_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_thread_suspend_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_thread_suspend_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_dir_scan_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_dir_scan_ffi.rs"));
}

pub(crate) use scheduler_sync_ffi::{Apc, Entity as SchedEntity, WakeList as SchedWakeList};
pub(crate) use win64_net_io_ffi::{Packet as IocpPacket, Spans as WnioSpans};
#[allow(unused_imports)]
pub(crate) use page_cache_ffi::CacheStats as PageCacheStats;
pub(crate) use va_folio_ffi::{Budget as VfBudget, Va as VfVa};
pub(crate) use win64_pipes_ffi::{
    Completion as WpipeCompletion, Create as WpipeCreate, Exit as WpipeExit, Info as WpipeInfo,
    Request as WpipeRequest, Step as WpipeStep, Target as WpipeTarget,
};
pub(crate) use dma_rings_ffi::{
    NvmeReceipt as DmaNvmeReceipt, RxFrame as DmaRxFrame, RxState as DmaRxState,
    Ticket as DmaBlockTicket, TxReceipt as DmaTxReceipt,
};
#[allow(unused_imports)]
pub(crate) use vfs_journal_ffi::{
    Epochs as VjEpochs, Journal as VjJournal, Node as VjNode, Pair as VjPair,
};
#[allow(unused_imports)]
pub(crate) use gpu_fence_ffi::FenceState as GfFenceState;
#[allow(unused_imports)]
pub(crate) use win64_window_ffi::{
    Bounds as WwBounds, Info as WwInfo, Input as WwInput, Layout as WwLayout,
    Message as WwMessage, Rect as WwRect,
};
#[allow(unused_imports)]
pub(crate) use mem_frames_ffi::{
    Counts as MfCounts, Mapping as MfMapping, Section as MfSection,
};
#[allow(unused_imports)]
pub(crate) use win64_audio_ring_ffi::{
    Header as WaHeader, Snapshot as WaSnapshot, Span as WaSpan,
};
#[allow(unused_imports)]
pub(crate) use wifi_station_ffi::BaBinding as WstBaBinding;
#[allow(unused_imports)]
pub(crate) use win64_sync_objects_ffi::{
    Create as WsCreate, Handles as WsHandles, Poll as WsPoll, Wakes as WsWakes,
    WS_HANDLES, WS_OBJECTS, WS_WAITERS,
};
#[allow(unused_imports)]
pub(crate) use ext4_extent_ffi::{EE_MAX_GROUPS, EE_MAX_SLOTS};
#[allow(unused_imports)]
pub(crate) use win64_jobs_ffi::{
    Info as WjInfo, JobList as WjJobList, Limits as WjLimits, Notice as WjNotice,
};
#[allow(unused_imports)]
pub(crate) use intel_mem_ffi::{
    Completion as ImCompletion, Descriptor as ImDescriptor, Plan as ImPlan, Reply as ImReply,
    Request as ImRequest, State as ImState, Va as ImVa, Word as ImWord,
};
#[allow(unused_imports)]
pub(crate) use browser_session_ffi::{
    Damage as BsDamage, Frame as BsFrame, Info as BsInfo, Presentation as BsPresentation,
    Seat as BsSeat, Surface as BsSurface,
};
#[allow(unused_imports)]
pub(crate) use win64_registry_ffi::KeyInfo as WregKeyInfo;
#[allow(unused_imports)]
pub(crate) use win64_heap_slab_ffi::{Pointer as WhPointer, Update as WhUpdate};
#[allow(unused_imports)]
pub(crate) use usb_xhci_ffi::{
    EventCursor as XhciEventCursor, Plan as XhciPlan, TrbPosition as XhciTrbPosition,
};
#[allow(unused_imports)]
pub(crate) use linux_proc_fds_ffi::{Batch as LpfBatch, Closed as LpfClosed, Info as LpfInfo};

/// Non-returning trap entry required by freestanding DerpL libraries.
/// Terminates via the kernel's non-allocating, non-unwinding fatal path.
#[unsafe(no_mangle)]
pub extern "C" fn derp_trap(msg: *const u8, len: usize) -> ! {
    let text = if msg.is_null() || len == 0 {
        "derp_trap"
    } else {
        let bounded = len.min(256);
        // SAFETY: DerpL passes a valid static UTF-8 diagnostic slice to `derp_trap`.
        let bytes = unsafe { core::slice::from_raw_parts(msg, bounded) };
        core::str::from_utf8(bytes).unwrap_or("derp_trap(non-utf8)")
    };
    crate::component_runtime::fatal(text)
}

/// Freestanding DerpL kernel zeroed allocator backed directly by `crate::HEAP`.
/// Avoids any symbol collision with userspace `mlibc` and carries zero per-block
/// size header overhead because callers pass symmetric `(size, align)` to free.
#[unsafe(no_mangle)]
pub extern "C" fn derp_kernel_alloc(size: usize, align: usize) -> *mut u8 {
    if size == 0 {
        return core::ptr::null_mut();
    }
    let Ok(layout) = core::alloc::Layout::from_size_align(size, align.max(1)) else {
        return core::ptr::null_mut();
    };
    // SAFETY: `size > 0`, `layout` is valid, and `crate::HEAP` is initialized before
    // any dynamic DerpL kernel table allocates. Returns null on OOM without panicking.
    unsafe { alloc::alloc::alloc_zeroed(layout) }
}

/// Symmetric freestanding DerpL kernel deallocator for blocks returned by `derp_kernel_alloc`.
#[unsafe(no_mangle)]
pub extern "C" fn derp_kernel_free(ptr: *mut u8, size: usize, align: usize) {
    if ptr.is_null() || size == 0 {
        return;
    }
    let Ok(layout) = core::alloc::Layout::from_size_align(size, align.max(1)) else {
        return;
    };
    // SAFETY: `ptr` was returned by `derp_kernel_alloc` with the identical `(size, align)`.
    unsafe { alloc::alloc::dealloc(ptr, layout) }
}

pub(crate) fn apc_attach(slot: usize, owner: u64) -> bool {
    scheduler_sync_ffi::alum_apc_attach(slot, owner)
}

pub(crate) fn apc_queue(slot: usize, owner: u64, item: Apc) -> bool {
    scheduler_sync_ffi::alum_apc_queue(slot, owner, item)
}

pub(crate) fn apc_retire(slot: usize, owner: u64) -> bool {
    scheduler_sync_ffi::alum_apc_retire(slot, owner)
}

#[allow(dead_code)]
pub(crate) fn rq_enqueue(cpu: usize, entity: SchedEntity, waking: bool) -> bool {
    scheduler_sync_ffi::alum_rq_enqueue(cpu, entity, waking)
}

#[allow(dead_code)]
pub(crate) fn rq_pick(cpu: usize, critical_budget: bool) -> u64 {
    scheduler_sync_ffi::alum_rq_pick(cpu, critical_budget)
}

#[allow(dead_code)]
pub(crate) fn rq_finish(cpu: usize, elapsed_ns: u64, sleep: bool) -> SchedEntity {
    scheduler_sync_ffi::alum_rq_finish(cpu, elapsed_ns, sleep)
}

pub(crate) fn wait_epoch(slot: usize) -> u64 {
    scheduler_sync_ffi::alum_wait_epoch(slot)
}

pub(crate) fn wait_wake(slot: usize, tid: u64, mode: u32, key: u64, all: bool) -> SchedWakeList {
    scheduler_sync_ffi::alum_wake_key(slot, tid, mode, key, all)
}

pub(crate) fn wait_park<P: FnMut() -> u32>(
    slot: usize,
    tid: u64,
    mode: u32,
    key: u64,
    seen: u64,
    try_only: bool,
    park: &mut P,
) -> u32 {
    unsafe extern "C" fn trampoline<P: FnMut() -> u32>(ctx: u64) -> u32 {
        // SAFETY: `ctx` points to the live stack-pinned `park` closure for the
        // synchronous duration of `alum_wait_key`.
        let cb = unsafe { &mut *(ctx as *mut P) };
        cb()
    }
    let ctx = (park as *mut P) as u64;
    // SAFETY: `trampoline` and `ctx` remain valid for the synchronous `alum_wait_key` call.
    unsafe {
        scheduler_sync_ffi::alum_wait_key(
            slot,
            tid,
            mode,
            key,
            seen,
            try_only,
            ctx,
            Some(trampoline::<P>),
        )
    }
}

pub(crate) fn alertable_wait<P, I>(
    slot: usize,
    owner: u64,
    park: &mut P,
    invoke: &mut I,
) -> u32
where
    P: FnMut() -> u32,
    I: FnMut(u64, u32, u64, u64) -> u32,
{
    struct Context<'a, P, I> {
        park: &'a mut P,
        invoke: &'a mut I,
    }
    unsafe extern "C" fn park_trampoline<P: FnMut() -> u32, I>(ctx: u64) -> u32 {
        // SAFETY: `ctx` points to the live stack-pinned `Context` for the duration of
        // `alum_alertable_wait`, which invokes `park` and `invoke` synchronously and never
        // overlaps them or retains `ctx` after return.
        let state = unsafe { &mut *(ctx as *mut Context<'_, P, I>) };
        (state.park)()
    }
    unsafe extern "C" fn invoke_trampoline<P, I: FnMut(u64, u32, u64, u64) -> u32>(
        ctx: u64,
        routine: u64,
        error: u32,
        bytes: u64,
        over: u64,
    ) -> u32 {
        // SAFETY: Same synchronous, non-overlapping lifetime as `park_trampoline`.
        let state = unsafe { &mut *(ctx as *mut Context<'_, P, I>) };
        (state.invoke)(routine, error, bytes, over)
    }
    let mut ctx = Context { park, invoke };
    let ctx_ptr = (&mut ctx as *mut Context<'_, P, I>) as u64;
    // SAFETY: Both function pointers and `ctx_ptr` remain valid for the synchronous call.
    unsafe {
        scheduler_sync_ffi::alum_alertable_wait(
            slot,
            owner,
            ctx_ptr,
            Some(park_trampoline::<P, I>),
            Some(invoke_trampoline::<P, I>),
        )
    }
}

// ============================================================================
// win64_net_io: IRQ-safe DerpL IOCP & scatter/stream math (IrqOrderedMutex)
// ============================================================================

pub(crate) fn iocp_create(id: u64, wake: u64) -> u32 {
    win64_net_io_ffi::wnio_create(id, wake)
}

pub(crate) fn iocp_destroy(id: u64) -> u32 {
    win64_net_io_ffi::wnio_destroy(id)
}

pub(crate) fn iocp_post(id: u64, packet: IocpPacket) -> Result<u64, u32> {
    let mut wake = 0u64;
    let rc = win64_net_io_ffi::wnio_post(id, packet, &mut wake);
    if rc == 0 { Ok(wake) } else { Err(rc) }
}

pub(crate) fn iocp_dequeue(id: u64) -> Result<(IocpPacket, u64), u32> {
    let mut packet = IocpPacket {
        key: 0,
        over: 0,
        bytes: 0,
        error: 0,
    };
    let mut wake = 0u64;
    let rc = win64_net_io_ffi::wnio_dequeue(id, &mut packet, &mut wake);
    if rc == 0 { Ok((packet, wake)) } else { Err(rc) }
}

pub(crate) fn wnio_spans(first: u32, second: u32, offset: u32, want: u32) -> Option<WnioSpans> {
    let mut out = WnioSpans {
        first_offset: 0,
        first_len: 0,
        second_offset: 0,
        second_len: 0,
    };
    let rc = win64_net_io_ffi::wnio_spans(first, second, offset, want, &mut out);
    (rc == 0).then_some(out)
}

pub(crate) fn wnio_send_cursor(sent: u32, total: u32, queued: u32, window: u32) -> Option<u32> {
    let next = win64_net_io_ffi::wnio_send_cursor(sent, total, queued, window);
    (next != u32::MAX).then_some(next)
}

pub(crate) fn wnio_open_socket(pid: u32, socket: u64, family: u32, udp: bool) -> u32 {
    win64_net_io_ffi::wnio_open_socket(pid, socket, family, udp)
}

#[allow(dead_code)]
pub(crate) fn wnio_set_modes(pid: u32, socket: u64, modes: u32) -> u32 {
    win64_net_io_ffi::wnio_set_modes(pid, socket, modes)
}

#[allow(dead_code)]
pub(crate) fn wnio_bind_port(pid: u32, socket: u64, port: u64, key: u64) -> u32 {
    win64_net_io_ffi::wnio_bind_port(pid, socket, port, key)
}

#[allow(dead_code)]
pub(crate) fn wnio_change(pid: u32, socket: u64, next: u32) -> u32 {
    win64_net_io_ffi::wnio_change(pid, socket, next)
}

#[allow(dead_code)]
pub(crate) fn wnio_cancel_io(pid: u32, socket: u64, over: u64, tid: u32) -> u32 {
    win64_net_io_ffi::wnio_cancel_io(pid, socket, over, tid)
}

pub(crate) fn wnio_retire_thread(pid: u32, tid: u32) -> u32 {
    win64_net_io_ffi::wnio_retire_thread(pid, tid)
}

#[allow(dead_code)]
pub(crate) fn wnio_retire_process(pid: u32) -> u32 {
    win64_net_io_ffi::wnio_retire_process(pid)
}

pub(crate) fn wnio_close_socket(pid: u32, socket: u64) -> u32 {
    win64_net_io_ffi::wnio_close_socket(pid, socket)
}

// ============================================================================
// page_cache: IRQ-safe DerpL extent/epoch/FlushTicket core (IrqOrderedMutex)
// ============================================================================

pub(crate) const PC_OK: i32 = 0;
pub(crate) const PC_FULL: i32 = 3;
pub(crate) const PC_INVALID: i32 = 4;
pub(crate) const PC_IO: i32 = 5;

pub(crate) fn pc_write(key: u64, offset: u64, len: usize, base: u64) -> i32 {
    page_cache_ffi::pc_write(key, offset, len, base)
}

pub(crate) fn pc_truncate(key: u64, eof: u64) -> i32 {
    page_cache_ffi::pc_truncate(key, eof)
}

pub(crate) fn pc_rename(src: u64, dst: u64) -> i32 {
    page_cache_ffi::pc_rename(src, dst)
}

pub(crate) fn pc_discard(key: u64) -> i32 {
    page_cache_ffi::pc_discard(key)
}

pub(crate) fn pc_epoch(layer: u32) -> u64 {
    page_cache_ffi::pc_epoch(layer)
}

pub(crate) fn pc_invalidate(mask: u32) {
    page_cache_ffi::pc_invalidate(mask);
}

#[allow(dead_code)]
pub(crate) fn pc_stats() -> PageCacheStats {
    page_cache_ffi::pc_stats()
}

/// Runs `apply` under DerpL's linear `FlushTicket` (exclusive per-file flush,
/// automatic rollback on `false`). Must be called with local IRQs enabled so
/// `apply` can perform blocking ext4 I/O outside all DerpL locks.
pub(crate) fn pc_flush<F: FnMut() -> bool>(key: u64, apply: &mut F) -> i32 {
    unsafe extern "C" fn trampoline<F: FnMut() -> bool>(ctx: usize, _key: u64) -> i32 {
        // SAFETY: `ctx` points to the live stack-pinned `apply` closure for the
        // synchronous duration of `pc_flush`.
        let cb = unsafe { &mut *(ctx as *mut F) };
        if cb() { PC_OK } else { PC_IO }
    }
    let ctx = (apply as *mut F) as usize;
    // SAFETY: `trampoline` and `ctx` remain valid for the synchronous `pc_flush` call.
    unsafe { page_cache_ffi::pc_flush(key, ctx, Some(trampoline::<F>)) }
}

// ============================================================================
// va_folio: IRQ-safe DerpL VA slab & folio budget core (0 unsafe FFI)
// ============================================================================

pub(crate) fn vf_size_class(bytes: u64) -> usize {
    va_folio_ffi::vf_size_class(bytes)
}

pub(crate) fn vf_generation() -> u64 {
    va_folio_ffi::vf_generation()
}

pub(crate) fn vf_alloc_fast(epoch: u64, cpu: usize, bytes: u64) -> VfVa {
    va_folio_ffi::vf_alloc_fast(epoch, cpu, bytes)
}

pub(crate) fn vf_alloc_refill(epoch: u64, cpu: usize, bytes: u64) -> VfVa {
    va_folio_ffi::vf_alloc_refill(epoch, cpu, bytes)
}

pub(crate) fn vf_register_chunk(epoch: u64, cpu: usize, bytes: u64, base: u64) -> VfVa {
    va_folio_ffi::vf_register_chunk(epoch, cpu, bytes, base)
}

pub(crate) fn vf_heap_alloc(epoch: u64, cpu: usize, bytes: u64, base: u64) -> VfVa {
    va_folio_ffi::vf_heap_alloc(epoch, cpu, bytes, base)
}

pub(crate) fn vf_heap_release(epoch: u64, addr: u64) -> u32 {
    va_folio_ffi::vf_heap_release(epoch, addr)
}

pub(crate) fn vf_finish(ticket: u64, success: bool) -> bool {
    va_folio_ffi::vf_finish(ticket, success)
}

pub(crate) fn vf_try_free_release(epoch: u64, addr: u64, size: u64) -> u32 {
    va_folio_ffi::vf_try_free_release(epoch, addr, size)
}

pub(crate) fn vf_try_decommit(epoch: u64, addr: u64, size: u64) -> u32 {
    va_folio_ffi::vf_try_decommit(epoch, addr, size)
}

pub(crate) fn vf_try_recommit(epoch: u64, addr: u64, size: u64) -> VfVa {
    va_folio_ffi::vf_try_recommit(epoch, addr, size)
}

pub(crate) fn vf_try_query(epoch: u64, addr: u64) -> VfVa {
    va_folio_ffi::vf_try_query(epoch, addr)
}

pub(crate) fn vf_reset_process(epoch: u64) -> u32 {
    va_folio_ffi::vf_reset_process(epoch)
}

pub(crate) fn vf_budget(total: u64, free: u64, clean: u64, extra: u64) -> VfBudget {
    va_folio_ffi::vf_budget(total, free, clean, extra)
}

// ============================================================================
// win64_pipes: IRQ-safe DerpL process-handle & lifecycle core (0 unsafe FFI)
// ============================================================================

pub(crate) fn wpipe_init_primary(pid: u32, event: u64) -> u32 {
    win64_pipes_ffi::wpipe_init_primary(pid, event)
}

pub(crate) fn wpipe_register_child(owner: u32, pid: u32, event: u64) -> Result<u64, u32> {
    let mut handle = 0u64;
    let err = win64_pipes_ffi::wpipe_register_child(owner, pid, event, &mut handle);
    if err == 0 { Ok(handle) } else { Err(err) }
}

pub(crate) fn wpipe_open_process(owner: u32, pid: u32, rights: u32) -> Result<u64, u32> {
    let mut handle = 0u64;
    let err = win64_pipes_ffi::wpipe_open_process(owner, pid, rights, &mut handle);
    if err == 0 { Ok(handle) } else { Err(err) }
}

pub(crate) fn wpipe_duplicate_process_handle(
    owner: u32,
    src: u64,
    handle: u64,
    dst: u64,
    rights: u32,
    options: u32,
) -> Result<u64, u32> {
    let mut out = 0u64;
    let err = win64_pipes_ffi::wpipe_duplicate_process_handle(
        owner, src, handle, dst, rights, options, &mut out,
    );
    if err == 0 { Ok(out) } else { Err(err) }
}

pub(crate) fn wpipe_process_target(owner: u32, handle: u64, access: u32) -> WpipeTarget {
    win64_pipes_ffi::wpipe_process_target(owner, handle, access)
}

pub(crate) fn wpipe_close_process_handle(owner: u32, handle: u64) -> bool {
    win64_pipes_ffi::wpipe_close_process_handle(owner, handle)
}

pub(crate) fn wpipe_get_exit_code(owner: u32, handle: u64) -> Result<u32, u32> {
    let mut code = 0u32;
    let err = win64_pipes_ffi::wpipe_get_exit_code(owner, handle, &mut code);
    if err == 0 { Ok(code) } else { Err(err) }
}

pub(crate) fn wpipe_process_wait_event(owner: u32, handle: u64) -> u64 {
    win64_pipes_ffi::wpipe_process_wait_event(owner, handle)
}

pub(crate) fn wpipe_register_thread(pid: u32, tid: u64) -> u32 {
    win64_pipes_ffi::wpipe_register_thread(pid, tid)
}

pub(crate) fn wpipe_thread_cancelled(tid: u64) -> bool {
    win64_pipes_ffi::wpipe_thread_cancelled(tid)
}

pub(crate) fn wpipe_next_cancelled(pid: u32, after: u64) -> u64 {
    win64_pipes_ffi::wpipe_next_cancelled(pid, after)
}

pub(crate) fn wpipe_mark_child_exited(pid: u32, code: u32) -> WpipeExit {
    win64_pipes_ffi::wpipe_mark_child_exited(pid, code)
}

pub(crate) fn wpipe_terminate_process_handle(owner: u32, handle: u64, code: u32) -> WpipeExit {
    win64_pipes_ffi::wpipe_terminate_process_handle(owner, handle, code)
}

pub(crate) fn wpipe_retire_thread(tid: u64) -> WpipeExit {
    win64_pipes_ffi::wpipe_retire_thread(tid)
}

pub(crate) fn wpipe_retire_pipe_io(tid: u64) -> WpipeExit {
    win64_pipes_ffi::wpipe_retire_pipe_io(tid)
}

#[allow(dead_code)]
pub(crate) fn wpipe_reap_child(pid: u32) -> u32 {
    win64_pipes_ffi::wpipe_reap_child(pid)
}

#[allow(dead_code)]
pub(crate) fn wpipe_create_pipe(create: WpipeCreate) -> Result<u64, u32> {
    let mut handle = 0u64;
    let err = win64_pipes_ffi::wpipe_create_pipe(create, &mut handle);
    if err == 0 { Ok(handle) } else { Err(err) }
}

#[allow(dead_code)]
pub(crate) fn wpipe_open_client(pid: u32, name: u64, access: u32, flags: u32) -> Result<u64, u32> {
    let mut handle = 0u64;
    let err = win64_pipes_ffi::wpipe_open_client(pid, name, access, flags, &mut handle);
    if err == 0 { Ok(handle) } else { Err(err) }
}

#[allow(dead_code)]
pub(crate) fn wpipe_duplicate_pipe(
    src: u32,
    h: u64,
    dst: u32,
    rights: u32,
    inherit: bool,
    options: u32,
    inherited: bool,
) -> Result<u64, u32> {
    let mut out = 0u64;
    let err = win64_pipes_ffi::wpipe_duplicate_pipe(
        src, h, dst, rights, inherit, options, inherited, &mut out,
    );
    if err == 0 { Ok(out) } else { Err(err) }
}

#[allow(dead_code)]
pub(crate) fn wpipe_submit_io(req: WpipeRequest) -> Result<u64, u32> {
    let mut ticket = 0u64;
    let err = win64_pipes_ffi::wpipe_submit_io(req, &mut ticket);
    if err == 0 { Ok(ticket) } else { Err(err) }
}

#[allow(dead_code)]
pub(crate) fn wpipe_disconnect_pipe(pid: u32, h: u64) -> u32 {
    win64_pipes_ffi::wpipe_disconnect_pipe(pid, h)
}

#[allow(dead_code)]
pub(crate) fn wpipe_pipe_info(pid: u32, h: u64) -> WpipeInfo {
    win64_pipes_ffi::wpipe_pipe_info(pid, h)
}

#[allow(dead_code)]
pub(crate) fn wpipe_configure_pipe(
    pid: u32,
    h: u64,
    modes: u32,
    mask: u32,
    flags: u32,
    mode: u32,
) -> u32 {
    win64_pipes_ffi::wpipe_configure_pipe(pid, h, modes, mask, flags, mode)
}

#[allow(dead_code)]
pub(crate) fn wpipe_close_pipe(pid: u32, h: u64) -> u32 {
    win64_pipes_ffi::wpipe_close_pipe(pid, h)
}

#[allow(dead_code)]
pub(crate) fn wpipe_cancel_io(pid: u32, h: u64, over: u64, tid: u64) -> u32 {
    win64_pipes_ffi::wpipe_cancel_io(pid, h, over, tid)
}

#[allow(dead_code)]
pub(crate) fn wpipe_progress(ticket: u64, immediate: bool) -> WpipeStep {
    win64_pipes_ffi::wpipe_progress(ticket, immediate)
}

#[allow(dead_code)]
pub(crate) fn wpipe_io_status(pid: u32, h: u64, over: u64) -> WpipeCompletion {
    win64_pipes_ffi::wpipe_io_status(pid, h, over)
}

#[allow(dead_code)]
pub(crate) fn wpipe_claim(ticket: u64) -> WpipeCompletion {
    win64_pipes_ffi::wpipe_claim(ticket)
}

#[allow(dead_code)]
pub(crate) fn wpipe_ack(ticket: u64) -> bool {
    win64_pipes_ffi::wpipe_ack(ticket)
}

#[allow(dead_code)]
pub(crate) fn wpipe_notification_modes(pid: u32, h: u64, modes: u32) -> u32 {
    win64_pipes_ffi::wpipe_notification_modes(pid, h, modes)
}

#[allow(dead_code)]
pub(crate) fn wpipe_sync_step(pid: u32, h: u64, op: u32, length: u32, waiting: bool) -> WpipeStep {
    win64_pipes_ffi::wpipe_sync_step(pid, h, op, length, waiting)
}

// ============================================================================
// dma_rings: IRQ-safe DerpL 802.11 BA RX reorder window (0 unsafe FFI)
// ============================================================================

pub(crate) fn dma_rx_open(
    id: usize,
    epoch: u64,
    tid: usize,
    head: usize,
    size: usize,
    last_pn: u64,
) -> bool {
    dma_rings_ffi::dma_rx_open(id, epoch, tid, head, size, last_pn)
}

pub(crate) fn dma_rx_state(id: usize, epoch: u64) -> DmaRxState {
    dma_rings_ffi::dma_rx_state(id, epoch)
}

pub(crate) fn dma_rx_insert(
    id: usize,
    epoch: u64,
    tid: usize,
    frame: DmaRxFrame,
    nssn: usize,
) -> u32 {
    dma_rings_ffi::dma_rx_insert(id, epoch, tid, frame, nssn)
}

pub(crate) fn dma_rx_release_to(id: usize, epoch: u64, nssn: usize) -> bool {
    dma_rings_ffi::dma_rx_release_to(id, epoch, nssn)
}

pub(crate) fn dma_rx_expire(id: usize, epoch: u64, now: u64, timeout: u64) -> bool {
    dma_rings_ffi::dma_rx_expire(id, epoch, now, timeout)
}

pub(crate) fn dma_rx_close(id: usize, epoch: u64, discard: bool) -> bool {
    dma_rings_ffi::dma_rx_close(id, epoch, discard)
}

pub(crate) fn dma_rx_pop(id: usize, epoch: u64) -> DmaRxFrame {
    dma_rings_ffi::dma_rx_pop(id, epoch)
}

pub(crate) fn dma_tx_open(lane: usize, epoch: u64, queue: u16, cursor: u16) -> bool {
    dma_rings_ffi::dma_tx_open(lane, epoch, queue, cursor)
}

pub(crate) fn dma_tx_submit(
    lane: usize,
    epoch: u64,
    tag: u64,
    sn: u16,
    frames: u8,
) -> DmaTxReceipt {
    dma_rings_ffi::dma_tx_submit(lane, epoch, tag, sn, frames)
}

pub(crate) fn dma_tx_publish(lane: usize, epoch: u64, next: u16) -> bool {
    dma_rings_ffi::dma_tx_publish(lane, epoch, next)
}

pub(crate) fn dma_tx_report(
    lane: usize,
    epoch: u64,
    queue: u16,
    next: u16,
    base: u16,
    bitmap: u64,
) -> usize {
    dma_rings_ffi::dma_tx_report(lane, epoch, queue, next, base, bitmap)
}

pub(crate) fn dma_tx_stop(lane: usize, epoch: u64, fenced: bool) -> bool {
    dma_rings_ffi::dma_tx_stop(lane, epoch, fenced)
}

pub(crate) fn dma_tx_pop(lane: usize, epoch: u64) -> DmaTxReceipt {
    dma_rings_ffi::dma_tx_pop(lane, epoch)
}

#[allow(dead_code)]
pub(crate) fn dma_nv_open(q: usize, epoch: u64, depth: usize) -> bool {
    dma_rings_ffi::dma_nv_open(q, epoch, depth)
}

#[allow(dead_code)]
pub(crate) fn dma_nv_submit(
    q: usize,
    epoch: u64,
    tag: u64,
    sector: u64,
    sectors: u32,
) -> DmaNvmeReceipt {
    dma_rings_ffi::dma_nv_submit(q, epoch, tag, sector, sectors)
}

#[allow(dead_code)]
pub(crate) fn dma_nv_publish(q: usize, epoch: u64, tail: usize) -> bool {
    dma_rings_ffi::dma_nv_publish(q, epoch, tail)
}

#[allow(dead_code)]
pub(crate) fn dma_nv_complete(
    q: usize,
    epoch: u64,
    index: usize,
    phase: bool,
    sqid: usize,
    sq_head: usize,
    cid: u16,
) -> DmaNvmeReceipt {
    dma_rings_ffi::dma_nv_complete(q, epoch, index, phase, sqid, sq_head, cid)
}

#[allow(dead_code)]
pub(crate) fn dma_nv_stop(q: usize, epoch: u64, fenced: bool) -> bool {
    dma_rings_ffi::dma_nv_stop(q, epoch, fenced)
}

#[allow(dead_code)]
pub(crate) fn dma_nv_drain(q: usize, epoch: u64) -> DmaNvmeReceipt {
    dma_rings_ffi::dma_nv_drain(q, epoch)
}

pub(crate) fn dma_block_open(
    ch: usize,
    epoch: u64,
    depth: usize,
    capacity: u64,
    limit: u32,
) -> bool {
    dma_rings_ffi::dma_block_open(ch, epoch, depth, capacity, limit)
}

pub(crate) fn dma_block_submit(
    ch: usize,
    epoch: u64,
    op: u32,
    sector: u64,
    sectors: u32,
) -> DmaBlockTicket {
    dma_rings_ffi::dma_block_submit(ch, epoch, op, sector, sectors)
}

pub(crate) fn dma_block_take(ch: usize, epoch: u64, peek: bool) -> DmaBlockTicket {
    dma_rings_ffi::dma_block_take(ch, epoch, peek)
}

pub(crate) fn dma_block_finish(ch: usize, epoch: u64, ticket: DmaBlockTicket) -> bool {
    dma_rings_ffi::dma_block_finish(ch, epoch, ticket)
}

pub(crate) fn dma_block_poll(ch: usize, epoch: u64, peek: bool) -> DmaBlockTicket {
    dma_rings_ffi::dma_block_poll(ch, epoch, peek)
}

pub(crate) fn dma_block_close(ch: usize, epoch: u64) -> bool {
    dma_rings_ffi::dma_block_close(ch, epoch)
}

// ============================================================================
// vfs_journal: IRQ-safe DerpL VFS/ext4 transaction, rename order & epoch core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn vj_read() -> VjJournal {
    vfs_journal_ffi::vj_read()
}

pub(crate) fn vj_io_failure() -> bool {
    vfs_journal_ffi::vj_io_failure()
}

#[allow(dead_code)]
pub(crate) fn vj_order(a: u64, b: u64) -> VjPair {
    vfs_journal_ffi::vj_order(a, b)
}

pub(crate) fn vj_reserve(a: u64, b: u64) -> u64 {
    vfs_journal_ffi::vj_reserve(a, b)
}

pub(crate) fn vj_release(ticket: u64) -> bool {
    vfs_journal_ffi::vj_release(ticket)
}

pub(crate) fn vj_epoch_bump(mask: u32) -> bool {
    vfs_journal_ffi::vj_epoch_bump(mask)
}

pub(crate) fn vj_epoch_read() -> VjEpochs {
    vfs_journal_ffi::vj_epoch_read()
}

#[allow(unused_imports)]
pub(crate) use vfs_journal_ffi::{
    vj_begin_commit, vj_body_durable, vj_checkpoint, vj_claim, vj_close, vj_commit_durable,
    vj_dirty, vj_forget, vj_get, vj_inspect, vj_lock, vj_materialize, vj_open, vj_put,
    vj_quarantine, vj_reap, vj_start, vj_track, vj_unlink, vj_unpin,
};

// ============================================================================
// gpu_fence: IRQ-safe DerpL GPU timeline, fence, BO/scanout & power deadline core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn gf_device_open() -> u64 {
    gpu_fence_ffi::gf_device_open()
}

#[allow(dead_code)]
pub(crate) fn gf_bo_register(epoch: u64, tag: u64) -> bool {
    gpu_fence_ffi::gf_bo_register(epoch, tag)
}

#[allow(dead_code)]
pub(crate) fn gf_bo_retire_request(epoch: u64, tag: u64) -> bool {
    gpu_fence_ffi::gf_bo_retire_request(epoch, tag)
}

#[allow(dead_code)]
pub(crate) fn gf_bo_pop_reclaim(epoch: u64) -> u64 {
    gpu_fence_ffi::gf_bo_pop_reclaim(epoch)
}

#[allow(dead_code)]
pub(crate) fn gf_submit_begin(epoch: u64, q: usize) -> u64 {
    gpu_fence_ffi::gf_submit_begin(epoch, q)
}

#[allow(dead_code)]
pub(crate) fn gf_submit_attach_bo(epoch: u64, q: usize, ticket: u64, tag: u64) -> bool {
    gpu_fence_ffi::gf_submit_attach_bo(epoch, q, ticket, tag)
}

#[allow(dead_code)]
pub(crate) fn gf_submit_abort(epoch: u64, q: usize, ticket: u64) -> bool {
    gpu_fence_ffi::gf_submit_abort(epoch, q, ticket)
}

#[allow(dead_code)]
pub(crate) fn gf_submit_commit(epoch: u64, q: usize, ticket: u64) -> u64 {
    gpu_fence_ffi::gf_submit_commit(epoch, q, ticket)
}

#[allow(dead_code)]
pub(crate) fn gf_fence_advance(epoch: u64, q: usize, sample: u64) -> bool {
    gpu_fence_ffi::gf_fence_advance(epoch, q, sample)
}

#[allow(dead_code)]
pub(crate) fn gf_fence_snapshot(epoch: u64, q: usize) -> GfFenceState {
    gpu_fence_ffi::gf_fence_snapshot(epoch, q)
}

#[allow(dead_code)]
pub(crate) fn gf_fence_fast_poll(epoch: u64, q: usize, target: u64, sample: u64) -> u32 {
    gpu_fence_ffi::gf_fence_fast_poll(epoch, q, target, sample)
}

#[allow(dead_code)]
pub(crate) fn gf_fence_wait(epoch: u64, q: usize, target: u64, spins: u32) -> u32 {
    gpu_fence_ffi::gf_fence_wait(epoch, q, target, spins)
}

#[allow(dead_code)]
pub(crate) fn gf_scanout_present(epoch: u64, head: usize, tag: u64) -> u64 {
    gpu_fence_ffi::gf_scanout_present(epoch, head, tag)
}

#[allow(dead_code)]
pub(crate) fn gf_scanout_vblank(epoch: u64, head: usize, flip: u64) -> bool {
    gpu_fence_ffi::gf_scanout_vblank(epoch, head, flip)
}

#[allow(dead_code)]
pub(crate) fn gf_device_poison(epoch: u64) -> bool {
    gpu_fence_ffi::gf_device_poison(epoch)
}

#[allow(dead_code)]
pub(crate) fn gf_device_drain(epoch: u64, dma_fenced: bool, display_stopped: bool) -> bool {
    gpu_fence_ffi::gf_device_drain(epoch, dma_fenced, display_stopped)
}

pub(crate) fn gf_idle_deadline(
    wake_held: bool,
    wake_until: u64,
    boosted: bool,
    boost_until: u64,
) -> u64 {
    gpu_fence_ffi::gf_idle_deadline(wake_held, wake_until, boosted, boost_until)
}

// ============================================================================
// win64_window: IRQ-safe DerpL Win64 HWND/native lease, Z-order & queue core
// ============================================================================

pub(crate) fn ww_create_window(
    pid: u32,
    tid: u64,
    parent: u64,
    native: u64,
    g: WwBounds,
    shown: bool,
) -> u64 {
    win64_window_ffi::ww_create_window(pid, tid, parent, native, g, shown)
}

pub(crate) fn ww_bind_native(h: u64, id: u64) -> bool {
    win64_window_ffi::ww_bind_native(h, id)
}

#[allow(dead_code)]
pub(crate) fn ww_hwnd_for_native(id: u64) -> u64 {
    win64_window_ffi::ww_hwnd_for_native(id)
}

#[allow(dead_code)]
pub(crate) fn ww_info(h: u64) -> WwInfo {
    win64_window_ffi::ww_info(h)
}

pub(crate) fn ww_destroy_window(h: u64) -> u32 {
    win64_window_ffi::ww_destroy_window(h)
}

pub(crate) fn ww_retire_thread(tid: u64) -> u32 {
    win64_window_ffi::ww_retire_thread(tid)
}

pub(crate) fn ww_retire_process(pid: u32) -> u32 {
    win64_window_ffi::ww_retire_process(pid)
}

pub(crate) fn ww_pop_retired_native() -> u64 {
    win64_window_ffi::ww_pop_retired_native()
}

#[allow(dead_code)]
pub(crate) fn ww_set_parent(h: u64, parent: u64) -> bool {
    win64_window_ffi::ww_set_parent(h, parent)
}

#[allow(dead_code)]
pub(crate) fn ww_set_z_order(h: u64, after: u64) -> bool {
    win64_window_ffi::ww_set_z_order(h, after)
}

#[allow(dead_code)]
pub(crate) fn ww_raise(h: u64) -> bool {
    win64_window_ffi::ww_raise(h)
}

#[allow(dead_code)]
pub(crate) fn ww_next_top(after: u64) -> u64 {
    win64_window_ffi::ww_next_top(after)
}

pub(crate) fn ww_set_visible(h: u64, shown: bool, activate: bool) -> bool {
    win64_window_ffi::ww_set_visible(h, shown, activate)
}

#[allow(dead_code)]
pub(crate) fn ww_set_foreground(h: u64) -> bool {
    win64_window_ffi::ww_set_foreground(h)
}

#[allow(dead_code)]
pub(crate) fn ww_set_focus(h: u64) -> bool {
    win64_window_ffi::ww_set_focus(h)
}

#[allow(dead_code)]
pub(crate) fn ww_set_capture(h: u64) -> bool {
    win64_window_ffi::ww_set_capture(h)
}

#[allow(dead_code)]
pub(crate) fn ww_input() -> WwInput {
    win64_window_ffi::ww_input()
}

#[allow(dead_code)]
pub(crate) fn ww_set_bounds(h: u64, g: WwBounds, accepts: bool) -> bool {
    win64_window_ffi::ww_set_bounds(h, g, accepts)
}

#[allow(dead_code)]
pub(crate) fn ww_hit_test_top(x: i32, y: i32) -> u64 {
    win64_window_ffi::ww_hit_test_top(x, y)
}

#[allow(dead_code)]
pub(crate) fn ww_subsurface_clip(a: WwRect, b: WwRect) -> WwRect {
    win64_window_ffi::ww_subsurface_clip(a, b)
}

#[allow(dead_code)]
pub(crate) fn ww_subsurface_layout(h: u64) -> WwLayout {
    win64_window_ffi::ww_subsurface_layout(h)
}

#[allow(dead_code)]
pub(crate) fn ww_set_dirty(h: u64, value: bool) -> bool {
    win64_window_ffi::ww_set_dirty(h, value)
}

#[allow(dead_code)]
pub(crate) fn ww_get_queue_status(tid: u64) -> u32 {
    win64_window_ffi::ww_get_queue_status(tid)
}

pub(crate) fn ww_ensure_queue(pid: u32, tid: u64) -> bool {
    win64_window_ffi::ww_ensure_queue(pid, tid)
}

#[allow(dead_code)]
pub(crate) fn ww_has_queue(pid: u32, tid: u64) -> bool {
    win64_window_ffi::ww_has_queue(pid, tid)
}

#[allow(dead_code)]
pub(crate) fn ww_post_thread_message(tid: u64, m: WwMessage) -> u32 {
    win64_window_ffi::ww_post_thread_message(tid, m)
}

#[allow(dead_code)]
pub(crate) fn ww_peek_thread_message(tid: u64, remove: bool, out: &mut WwMessage) -> bool {
    win64_window_ffi::ww_peek_thread_message(tid, remove, out)
}

// ============================================================================
// mem_frames: IRQ-safe DerpL mapping ledger, TLB shootdown & section core
// ============================================================================

pub(crate) fn mf_configure(mask: u64) -> bool {
    mem_frames_ffi::mf_configure(mask)
}

pub(crate) fn mf_register(phys: u64, class_pages: u64, units: u64) -> u64 {
    mem_frames_ffi::mf_register(phys, class_pages, units)
}

pub(crate) fn mf_unregister(frame: u64) -> bool {
    mem_frames_ffi::mf_unregister(frame)
}

#[allow(dead_code)]
pub(crate) fn mf_quarantine(frame: u64) -> bool {
    mem_frames_ffi::mf_quarantine(frame)
}

#[allow(dead_code)]
pub(crate) fn mf_restore(frame: u64) -> bool {
    mem_frames_ffi::mf_restore(frame)
}

#[allow(dead_code)]
pub(crate) fn mf_counts(class_pages: u64) -> MfCounts {
    mem_frames_ffi::mf_counts(class_pages)
}

#[allow(dead_code)]
pub(crate) fn mf_pin(frame: u64) -> u64 {
    mem_frames_ffi::mf_pin(frame)
}

#[allow(dead_code)]
pub(crate) fn mf_unpin(ticket: u64) -> bool {
    mem_frames_ffi::mf_unpin(ticket)
}

pub(crate) fn mf_section_create(
    pid: u32,
    frame: u64,
    size_bytes: u64,
    max_protect: u32,
) -> u64 {
    mem_frames_ffi::mf_section_create(pid, frame, size_bytes, max_protect)
}

#[allow(dead_code)]
pub(crate) fn mf_section_duplicate(pid: u32, grant: u64, dest_pid: u32, rights: u32) -> u64 {
    mem_frames_ffi::mf_section_duplicate(pid, grant, dest_pid, rights)
}

pub(crate) fn mf_section_close(pid: u32, grant: u64) -> bool {
    mem_frames_ffi::mf_section_close(pid, grant)
}

#[allow(dead_code)]
pub(crate) fn mf_section_query(section_id: u64) -> MfSection {
    mem_frames_ffi::mf_section_query(section_id)
}

pub(crate) fn mf_pop_section() -> MfSection {
    mem_frames_ffi::mf_pop_section()
}

#[allow(dead_code)]
pub(crate) fn mf_map(pid: u32, base_va: u64, frame: u64, flags: u32) -> u64 {
    mem_frames_ffi::mf_map(pid, base_va, frame, flags)
}

#[allow(dead_code)]
pub(crate) fn mf_map_view(
    pid: u32,
    base_va: u64,
    grant: u64,
    offset: u64,
    bytes: u64,
    protect: u32,
) -> u64 {
    mem_frames_ffi::mf_map_view(pid, base_va, grant, offset, bytes, protect)
}

#[allow(dead_code)]
pub(crate) fn mf_lookup(id: u64) -> MfMapping {
    mem_frames_ffi::mf_lookup(id)
}

#[allow(dead_code)]
pub(crate) fn mf_unmap_begin(id: u64) -> u64 {
    mem_frames_ffi::mf_unmap_begin(id)
}

#[allow(dead_code)]
pub(crate) fn mf_retire_process(pid: u32) -> u64 {
    mem_frames_ffi::mf_retire_process(pid)
}

#[allow(dead_code)]
pub(crate) fn mf_shootdown_ack(cpu_mask: u64, epoch: u64) -> bool {
    mem_frames_ffi::mf_shootdown_ack(cpu_mask, epoch)
}

#[allow(dead_code)]
pub(crate) fn mf_pop_reclaimable() -> MfMapping {
    mem_frames_ffi::mf_pop_reclaimable()
}

// ============================================================================
// win64_audio_ring: IRQ-safe DerpL WASAPI & waveOut ring/clock/lease core
// ============================================================================

pub(crate) fn wa_open(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_open(i, epoch)
}

pub(crate) fn wa_initialize(i: usize, epoch: u64, capacity: u32) -> u32 {
    win64_audio_ring_ffi::wa_initialize(i, epoch, capacity)
}

#[allow(dead_code)]
pub(crate) fn wa_state(i: usize, epoch: u64) -> WaSnapshot {
    win64_audio_ring_ffi::wa_state(i, epoch)
}

#[allow(dead_code)]
pub(crate) fn wa_get_buffer(i: usize, epoch: u64, frames: u32) -> WaSpan {
    win64_audio_ring_ffi::wa_get_buffer(i, epoch, frames)
}

#[allow(dead_code)]
pub(crate) fn wa_release_buffer(i: usize, epoch: u64, ticket: u64, written: u32) -> u32 {
    win64_audio_ring_ffi::wa_release_buffer(i, epoch, ticket, written)
}

#[allow(dead_code)]
pub(crate) fn wa_begin_read(i: usize, epoch: u64, demand: u32) -> WaSpan {
    win64_audio_ring_ffi::wa_begin_read(i, epoch, demand)
}

#[allow(dead_code)]
pub(crate) fn wa_finish_read(i: usize, epoch: u64, ticket: u64, accepted: u32) -> u32 {
    win64_audio_ring_ffi::wa_finish_read(i, epoch, ticket, accepted)
}

pub(crate) fn wa_start(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_start(i, epoch)
}

pub(crate) fn wa_stop(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_stop(i, epoch)
}

pub(crate) fn wa_reset(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_reset(i, epoch)
}

pub(crate) fn wa_close(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_close(i, epoch)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_open(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_wave_open(i, epoch)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_prepare(i: usize, epoch: u64, key: u64, bytes: u32) -> WaHeader {
    win64_audio_ring_ffi::wa_wave_prepare(i, epoch, key, bytes)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_unprepare(i: usize, epoch: u64, key: u64) -> WaHeader {
    win64_audio_ring_ffi::wa_wave_unprepare(i, epoch, key)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_write(i: usize, epoch: u64, key: u64, bytes: u32) -> WaHeader {
    win64_audio_ring_ffi::wa_wave_write(i, epoch, key, bytes)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_query(i: usize, epoch: u64, key: u64) -> WaHeader {
    win64_audio_ring_ffi::wa_wave_query(i, epoch, key)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_complete(i: usize, epoch: u64, ticket: u64) -> u32 {
    win64_audio_ring_ffi::wa_wave_complete(i, epoch, ticket)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_reset(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_wave_reset(i, epoch)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_close(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_wave_close(i, epoch)
}

#[allow(dead_code)]
pub(crate) fn wa_wave_take_done(i: usize, epoch: u64) -> WaHeader {
    win64_audio_ring_ffi::wa_wave_take_done(i, epoch)
}

// ============================================================================
// wifi_station: IRQ-safe DerpL iwlwifi association, CCMP replay & BAID core
// ============================================================================

pub(crate) fn wst_begin(bssid: u64, now: u64, deadline: u64) -> u64 {
    wifi_station_ffi::wst_begin(bssid, now, deadline)
}

#[allow(dead_code)]
pub(crate) fn wst_phase(epoch: u64) -> u32 {
    wifi_station_ffi::wst_phase(epoch)
}

#[allow(dead_code)]
pub(crate) fn wst_authenticated(epoch: u64) -> bool {
    wifi_station_ffi::wst_authenticated(epoch)
}

#[allow(dead_code)]
pub(crate) fn wst_associated(epoch: u64, aid: u32) -> bool {
    wifi_station_ffi::wst_associated(epoch, aid)
}

#[allow(dead_code)]
pub(crate) fn wst_notification(
    epoch: u64,
    now: u64,
    link: u32,
    status: u32,
    start: u32,
    config: u32,
) -> bool {
    wifi_station_ffi::wst_notification(epoch, now, link, status, start, config)
}

#[allow(dead_code)]
pub(crate) fn wst_associated_beacon(epoch: u64, now: u64, sender: u64, bssid: u64) -> bool {
    wifi_station_ffi::wst_associated_beacon(epoch, now, sender, bssid)
}

#[allow(dead_code)]
pub(crate) fn wst_expire(epoch: u64, now: u64) -> bool {
    wifi_station_ffi::wst_expire(epoch, now)
}

#[allow(dead_code)]
pub(crate) fn wst_m1(epoch: u64, replay: u64) -> bool {
    wifi_station_ffi::wst_m1(epoch, replay)
}

#[allow(dead_code)]
pub(crate) fn wst_m3(
    epoch: u64,
    replay: u64,
    ptk: u64,
    gtk: u64,
    index: u32,
    rsc: u64,
) -> bool {
    wifi_station_ffi::wst_m3(epoch, replay, ptk, gtk, index, rsc)
}

#[allow(dead_code)]
pub(crate) fn wst_authorize(
    epoch: u64,
    replay: u64,
    m4_ok: bool,
    ptk_ok: bool,
    gtk_ok: bool,
) -> bool {
    wifi_station_ffi::wst_authorize(epoch, replay, m4_ok, ptk_ok, gtk_ok)
}

#[allow(dead_code)]
pub(crate) fn wst_rekey(
    epoch: u64,
    group: bool,
    previous: u64,
    serial: u64,
    index: u32,
    rsc: u64,
) -> bool {
    wifi_station_ffi::wst_rekey(epoch, group, previous, serial, index, rsc)
}

#[allow(dead_code)]
pub(crate) fn wst_rx(
    epoch: u64,
    group: bool,
    serial: u64,
    index: u32,
    tid: usize,
    pn: u64,
) -> bool {
    wifi_station_ffi::wst_rx(epoch, group, serial, index, tid, pn)
}

#[allow(dead_code)]
pub(crate) fn wst_floor(epoch: u64, group: bool, serial: u64, index: u32, tid: usize) -> u64 {
    wifi_station_ffi::wst_floor(epoch, group, serial, index, tid)
}

#[allow(dead_code)]
pub(crate) fn wst_ba_reserve(epoch: u64, tid: usize) -> u64 {
    wifi_station_ffi::wst_ba_reserve(epoch, tid)
}

#[allow(dead_code)]
pub(crate) fn wst_ba_bind(epoch: u64, tid: usize, ticket: u64, baid: u32) -> bool {
    wifi_station_ffi::wst_ba_bind(epoch, tid, ticket, baid)
}

#[allow(dead_code)]
pub(crate) fn wst_ba_lookup(epoch: u64, tid: usize) -> WstBaBinding {
    wifi_station_ffi::wst_ba_lookup(epoch, tid)
}

#[allow(dead_code)]
pub(crate) fn wst_ba_release(epoch: u64, tid: usize, ticket: u64, baid: u32) -> bool {
    wifi_station_ffi::wst_ba_release(epoch, tid, ticket, baid)
}

pub(crate) fn wst_disconnect(epoch: u64) -> bool {
    wifi_station_ffi::wst_disconnect(epoch)
}

pub(crate) fn wst_finish(epoch: u64) -> bool {
    wifi_station_ffi::wst_finish(epoch)
}

// ============================================================================
// win64_sync_objects: IRQ-safe DerpL Win64 Event/Mutex/Semaphore/WaitAll core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn ws_create(c: WsCreate, out: &mut u64) -> u32 {
    win64_sync_objects_ffi::ws_create(c, out)
}

#[allow(dead_code)]
pub(crate) fn ws_open_named(pid: u32, name: u64, kind: u32, access: u32, out: &mut u64) -> u32 {
    win64_sync_objects_ffi::ws_open_named(pid, name, kind, access, out)
}

#[allow(dead_code)]
pub(crate) fn ws_duplicate_handle(
    pid: u32,
    h: u64,
    dest: u32,
    access: u32,
    out: &mut u64,
) -> u32 {
    win64_sync_objects_ffi::ws_duplicate_handle(pid, h, dest, access, out)
}

#[allow(dead_code)]
pub(crate) fn ws_pin_registered(pid: u32, h: u64, completion: bool, out: &mut u64) -> u32 {
    win64_sync_objects_ffi::ws_pin_registered(pid, h, completion, out)
}

#[allow(dead_code)]
pub(crate) fn ws_query_thread(pid: u32, h: u64, tid: &mut u64, code: &mut u32) -> u32 {
    win64_sync_objects_ffi::ws_query_thread(pid, h, tid, code)
}

#[allow(dead_code)]
pub(crate) fn ws_probe_wait(
    pid: u32,
    tid: u64,
    handles: &mut WsHandles,
    count: u32,
    wait_all: bool,
) -> WsPoll {
    win64_sync_objects_ffi::ws_probe_wait(pid, tid, handles, count, wait_all)
}

#[allow(dead_code)]
pub(crate) fn ws_arm_wait(
    pid: u32,
    tid: u64,
    handles: &mut WsHandles,
    count: u32,
    wait_all: bool,
) -> WsPoll {
    win64_sync_objects_ffi::ws_arm_wait(pid, tid, handles, count, wait_all)
}

#[allow(dead_code)]
pub(crate) fn ws_finish_wait(pid: u32, tid: u64, cancel: bool) -> WsPoll {
    win64_sync_objects_ffi::ws_finish_wait(pid, tid, cancel)
}

#[allow(dead_code)]
pub(crate) fn ws_close_handle(pid: u32, h: u64, wakes: &mut WsWakes) -> u32 {
    win64_sync_objects_ffi::ws_close_handle(pid, h, wakes)
}

pub(crate) fn ws_retire_process(pid: u32) -> u32 {
    win64_sync_objects_ffi::ws_retire_process(pid)
}

#[allow(dead_code)]
pub(crate) fn ws_set_event(pid: u32, h: u64, wakes: &mut WsWakes) -> u32 {
    win64_sync_objects_ffi::ws_set_event(pid, h, wakes)
}

#[allow(dead_code)]
pub(crate) fn ws_pulse_event(pid: u32, h: u64, wakes: &mut WsWakes) -> u32 {
    win64_sync_objects_ffi::ws_pulse_event(pid, h, wakes)
}

#[allow(dead_code)]
pub(crate) fn ws_reset_event(pid: u32, h: u64) -> u32 {
    win64_sync_objects_ffi::ws_reset_event(pid, h)
}

#[allow(dead_code)]
pub(crate) fn ws_release_mutex(pid: u32, tid: u64, h: u64, wakes: &mut WsWakes) -> u32 {
    win64_sync_objects_ffi::ws_release_mutex(pid, tid, h, wakes)
}

#[allow(dead_code)]
pub(crate) fn ws_release_semaphore(
    pid: u32,
    h: u64,
    delta: u32,
    previous: &mut u32,
    wakes: &mut WsWakes,
) -> u32 {
    win64_sync_objects_ffi::ws_release_semaphore(pid, h, delta, previous, wakes)
}

pub(crate) fn ws_complete_thread(tid: u64, code: u32, wakes: &mut WsWakes) -> u32 {
    win64_sync_objects_ffi::ws_complete_thread(tid, code, wakes)
}

// ============================================================================
// win64_jobs: IRQ-safe DerpL Win64 job objects & commit accounting core
// ============================================================================

pub(crate) fn wj_reset() {
    win64_jobs_ffi::wj_reset()
}

pub(crate) fn wj_create(owner: u32, out: &mut u64) -> u32 {
    win64_jobs_ffi::wj_create(owner, out)
}

#[allow(dead_code)]
pub(crate) fn wj_duplicate(owner: u32, h: u64, dest: u32, out: &mut u64) -> u32 {
    win64_jobs_ffi::wj_duplicate(owner, h, dest, out)
}

pub(crate) fn wj_set_limits(owner: u32, h: u64, l: WjLimits) -> u32 {
    win64_jobs_ffi::wj_set_limits(owner, h, l)
}

pub(crate) fn wj_query(owner: u32, h: u64) -> WjInfo {
    win64_jobs_ffi::wj_query(owner, h)
}

#[allow(dead_code)]
pub(crate) fn wj_process(pid: u32) -> WjInfo {
    win64_jobs_ffi::wj_process(pid)
}

pub(crate) fn wj_contains(owner: u32, h: u64, pid: u32, yes: &mut bool) -> u32 {
    win64_jobs_ffi::wj_contains(owner, h, pid, yes)
}

pub(crate) fn wj_associate(owner: u32, h: u64, port: u64, key: u64) -> u32 {
    win64_jobs_ffi::wj_associate(owner, h, port, key)
}

pub(crate) fn wj_assign(owner: u32, h: u64, pid: u32) -> u32 {
    win64_jobs_ffi::wj_assign(owner, h, pid)
}

pub(crate) fn wj_start(parent: u32, pid: u32, count: u32, list: &mut WjJobList) -> u32 {
    win64_jobs_ffi::wj_start(parent, pid, count, list)
}

pub(crate) fn wj_terminate(owner: u32, h: u64, code: u32) -> u32 {
    win64_jobs_ffi::wj_terminate(owner, h, code)
}

pub(crate) fn wj_close(owner: u32, h: u64) -> u32 {
    win64_jobs_ffi::wj_close(owner, h)
}

pub(crate) fn wj_pop_kill_pid(code: &mut u32) -> u32 {
    win64_jobs_ffi::wj_pop_kill_pid(code)
}

pub(crate) fn wj_pop_notice() -> WjNotice {
    win64_jobs_ffi::wj_pop_notice()
}

pub(crate) fn wj_retire_process(pid: u32) -> u32 {
    win64_jobs_ffi::wj_retire_process(pid)
}

#[allow(dead_code)]
pub(crate) fn wj_reserve(pid: u32, kind: u32, key: u64, bytes: u64, ticket: &mut u64) -> u32 {
    win64_jobs_ffi::wj_reserve(pid, kind, key, bytes, ticket)
}

#[allow(dead_code)]
pub(crate) fn wj_publish(pid: u32, ticket: u64) -> u32 {
    win64_jobs_ffi::wj_publish(pid, ticket)
}

#[allow(dead_code)]
pub(crate) fn wj_rollback(pid: u32, ticket: u64) -> u32 {
    win64_jobs_ffi::wj_rollback(pid, ticket)
}

#[allow(dead_code)]
pub(crate) fn wj_release(pid: u32, kind: u32, key: u64, amount: u64) -> u32 {
    win64_jobs_ffi::wj_release(pid, kind, key, amount)
}

pub(crate) fn wj_release_thread(pid: u32, tid: u64) -> u32 {
    win64_jobs_ffi::wj_release_thread(pid, tid)
}

// ============================================================================
// intel_mem: IRQ-safe DerpL Intel GGTT/PPGTT VA range & GuC CTB ring core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn im_va_open(vm: usize, epoch: u64, limit: u64) -> bool {
    intel_mem_ffi::im_va_open(vm, epoch, limit)
}

#[allow(dead_code)]
pub(crate) fn im_va_claim(
    vm: usize,
    epoch: u64,
    owner: u64,
    low: u64,
    high: u64,
    bytes: u64,
    align: u64,
    fixed: bool,
) -> ImVa {
    intel_mem_ffi::im_va_claim(vm, epoch, owner, low, high, bytes, align, fixed)
}

#[allow(dead_code)]
pub(crate) fn im_va_release(v: ImVa, fenced: bool) -> bool {
    intel_mem_ffi::im_va_release(v, fenced)
}

#[allow(dead_code)]
pub(crate) fn im_va_drain_owner(vm: usize, epoch: u64, owner: u64, fenced: bool) -> ImVa {
    intel_mem_ffi::im_va_drain_owner(vm, epoch, owner, fenced)
}

#[allow(dead_code)]
pub(crate) fn im_va_stop(vm: usize, epoch: u64, fenced: bool) -> bool {
    intel_mem_ffi::im_va_stop(vm, epoch, fenced)
}

#[allow(dead_code)]
pub(crate) fn im_va_drain(vm: usize, epoch: u64) -> ImVa {
    intel_mem_ffi::im_va_drain(vm, epoch)
}

#[allow(dead_code)]
pub(crate) fn im_ct_open(
    q: usize,
    epoch: u64,
    tx: u32,
    rx: u32,
    budget: u32,
    padded: bool,
) -> bool {
    intel_mem_ffi::im_ct_open(q, epoch, tx, rx, budget, padded)
}

#[allow(dead_code)]
pub(crate) fn im_ct_send(
    q: usize,
    epoch: u64,
    d: ImDescriptor,
    r: ImRequest,
    now: u64,
) -> ImPlan {
    intel_mem_ffi::im_ct_send(q, epoch, d, r, now)
}

#[allow(dead_code)]
pub(crate) fn im_ct_word(plan: ImPlan, offset: u32, payload: u32) -> ImWord {
    intel_mem_ffi::im_ct_word(plan, offset, payload)
}

#[allow(dead_code)]
pub(crate) fn im_ct_receive(
    q: usize,
    epoch: u64,
    d: ImDescriptor,
    r: ImReply,
    now: u64,
) -> ImCompletion {
    intel_mem_ffi::im_ct_receive(q, epoch, d, r, now)
}

#[allow(dead_code)]
pub(crate) fn im_ct_poll(q: usize, epoch: u64, now: u64) -> ImState {
    intel_mem_ffi::im_ct_poll(q, epoch, now)
}

#[allow(dead_code)]
pub(crate) fn im_ct_stop(q: usize, epoch: u64, fenced: bool) -> bool {
    intel_mem_ffi::im_ct_stop(q, epoch, fenced)
}

#[allow(dead_code)]
pub(crate) fn im_ct_drain(q: usize, epoch: u64) -> ImCompletion {
    intel_mem_ffi::im_ct_drain(q, epoch)
}

// ============================================================================
// browser_session: IRQ-safe DerpL compositor surface, grab & deadline core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn bs_surface_create(owner: u64, surface: BsSurface, period_ns: u64) -> u64 {
    browser_session_ffi::bs_surface_create(owner, surface, period_ns)
}

#[allow(dead_code)]
pub(crate) fn bs_surface_info(h: u64) -> BsInfo {
    browser_session_ffi::bs_surface_info(h)
}

#[allow(dead_code)]
pub(crate) fn bs_surface_configure(h: u64, surface: BsSurface) -> bool {
    browser_session_ffi::bs_surface_configure(h, surface)
}

#[allow(dead_code)]
pub(crate) fn bs_surface_destroy(h: u64) -> bool {
    browser_session_ffi::bs_surface_destroy(h)
}

#[allow(dead_code)]
pub(crate) fn bs_workspace_switch(workspace: u64) -> BsSeat {
    browser_session_ffi::bs_workspace_switch(workspace)
}

#[allow(dead_code)]
pub(crate) fn bs_input_state() -> BsSeat {
    browser_session_ffi::bs_input_state()
}

#[allow(dead_code)]
pub(crate) fn bs_focus(h: u64) -> bool {
    browser_session_ffi::bs_focus(h)
}

#[allow(dead_code)]
pub(crate) fn bs_pointer_target(x: i32, y: i32) -> u64 {
    browser_session_ffi::bs_pointer_target(x, y)
}

#[allow(dead_code)]
pub(crate) fn bs_capture(h: u64, moving: bool) -> bool {
    browser_session_ffi::bs_capture(h, moving)
}

#[allow(dead_code)]
pub(crate) fn bs_drag_move(h: u64, x: i32, y: i32) -> bool {
    browser_session_ffi::bs_drag_move(h, x, y)
}

#[allow(dead_code)]
pub(crate) fn bs_release_capture(h: u64) -> bool {
    browser_session_ffi::bs_release_capture(h)
}

#[allow(dead_code)]
pub(crate) fn bs_producer_start() -> u64 {
    browser_session_ffi::bs_producer_start()
}

#[allow(dead_code)]
pub(crate) fn bs_shutdown_begin() {
    browser_session_ffi::bs_shutdown_begin()
}

#[allow(dead_code)]
pub(crate) fn bs_producer_join(ticket: u64) -> bool {
    browser_session_ffi::bs_producer_join(ticket)
}

#[allow(dead_code)]
pub(crate) fn bs_can_retire_gpu() -> bool {
    browser_session_ffi::bs_can_retire_gpu()
}

#[allow(dead_code)]
pub(crate) fn bs_frame_request(h: u64, now: u64, input_ns: u64, damage: BsDamage) -> u64 {
    browser_session_ffi::bs_frame_request(h, now, input_ns, damage)
}

pub(crate) fn bs_next_deadline(now: u64, renderer: u64, poll_ns: u64) -> u64 {
    browser_session_ffi::bs_next_deadline(now, renderer, poll_ns)
}

#[allow(dead_code)]
pub(crate) fn bs_frame_take(h: u64, now: u64) -> BsFrame {
    browser_session_ffi::bs_frame_take(h, now)
}

#[allow(dead_code)]
pub(crate) fn bs_present_complete(h: u64, sequence: u64, now: u64) -> BsPresentation {
    browser_session_ffi::bs_present_complete(h, sequence, now)
}

// ============================================================================
// win64_registry: IRQ-safe DerpL Win64 HKEY leases, pending-delete & watch core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn wreg_open_key(
    pid: u32,
    parent: u64,
    name: u64,
    access: u32,
    create: bool,
) -> WregKeyInfo {
    win64_registry_ffi::wreg_open_key(pid, parent, name, access, create)
}

#[allow(dead_code)]
pub(crate) fn wreg_resolve(pid: u32, hkey: u64, need: u32) -> WregKeyInfo {
    win64_registry_ffi::wreg_resolve(pid, hkey, need)
}

#[allow(dead_code)]
pub(crate) fn wreg_close_key(pid: u32, hkey: u64) -> u32 {
    win64_registry_ffi::wreg_close_key(pid, hkey)
}

pub(crate) fn wreg_retire_process(pid: u32) -> u32 {
    win64_registry_ffi::wreg_retire_process(pid)
}

#[allow(dead_code)]
pub(crate) fn wreg_mutate(pid: u32, hkey: u64, change: u32) -> u32 {
    win64_registry_ffi::wreg_mutate(pid, hkey, change)
}

#[allow(dead_code)]
pub(crate) fn wreg_delete_key(pid: u32, hkey: u64, recursive: bool) -> u32 {
    win64_registry_ffi::wreg_delete_key(pid, hkey, recursive)
}

#[allow(dead_code)]
pub(crate) fn wreg_rename_key(pid: u32, hkey: u64, name: u64) -> u32 {
    win64_registry_ffi::wreg_rename_key(pid, hkey, name)
}

#[allow(dead_code)]
pub(crate) fn wreg_watch(
    pid: u32,
    hkey: u64,
    subtree: bool,
    filter: u32,
    event_handle: u64,
) -> u32 {
    win64_registry_ffi::wreg_watch(pid, hkey, subtree, filter, event_handle)
}

pub(crate) fn wreg_pop_signal_event() -> u64 {
    win64_registry_ffi::wreg_pop_signal_event()
}

#[allow(dead_code)]
pub(crate) fn wreg_epoch() -> u64 {
    win64_registry_ffi::wreg_epoch()
}

#[allow(dead_code)]
pub(crate) fn wreg_dirty() -> bool {
    win64_registry_ffi::wreg_dirty()
}

#[allow(dead_code)]
pub(crate) fn wreg_mark_persisted(snapshot: u64) -> bool {
    win64_registry_ffi::wreg_mark_persisted(snapshot)
}

pub(crate) fn wreg_clear_session() -> bool {
    win64_registry_ffi::wreg_clear_session()
}

// ============================================================================
// win64_heap_slab: IRQ-safe DerpL Win64 out-of-line chunk/subpage/slot core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn wh_size_class(bytes: u64) -> usize {
    win64_heap_slab_ffi::wh_size_class(bytes)
}

pub(crate) fn wh_generation() -> u64 {
    win64_heap_slab_ffi::wh_generation()
}

pub(crate) fn wh_chunk_register(epoch: u64, base: u64) -> u64 {
    win64_heap_slab_ffi::wh_chunk_register(epoch, base)
}

pub(crate) fn wh_chunk_lookup(addr: u64) -> u64 {
    win64_heap_slab_ffi::wh_chunk_lookup(addr)
}

#[allow(dead_code)]
pub(crate) fn wh_chunk_retire(chunk: u64, base: u64) -> bool {
    win64_heap_slab_ffi::wh_chunk_retire(chunk, base)
}

#[allow(dead_code)]
pub(crate) fn wh_subpage_claim(chunk: u64, addr: u64, cls: usize) -> u64 {
    win64_heap_slab_ffi::wh_subpage_claim(chunk, addr, cls)
}

#[allow(dead_code)]
pub(crate) fn wh_subpage_release(page: u64, addr: u64) -> bool {
    win64_heap_slab_ffi::wh_subpage_release(page, addr)
}

#[allow(dead_code)]
pub(crate) fn wh_validate_ptr(addr: u64) -> WhPointer {
    win64_heap_slab_ffi::wh_validate_ptr(addr)
}

#[allow(dead_code)]
pub(crate) fn wh_contains_range(epoch: u64, addr: u64, len: u64) -> bool {
    win64_heap_slab_ffi::wh_contains_range(epoch, addr, len)
}

#[allow(dead_code)]
pub(crate) fn wh_slot_alloc(page: u64, addr: u64) -> WhUpdate {
    win64_heap_slab_ffi::wh_slot_alloc(page, addr)
}

#[allow(dead_code)]
pub(crate) fn wh_slot_free(page: u64, addr: u64) -> WhUpdate {
    win64_heap_slab_ffi::wh_slot_free(page, addr)
}

#[allow(dead_code)]
pub(crate) fn wh_slot_recycle(page: u64, addr: u64) -> bool {
    win64_heap_slab_ffi::wh_slot_recycle(page, addr)
}

pub(crate) fn wh_reset_process(epoch: u64) -> bool {
    win64_heap_slab_ffi::wh_reset_process(epoch)
}

// ============================================================================
// usb_xhci: IRQ-safe DerpL xHCI TRB rings, cycle state & cancel fence core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn xhci_controller_open(command: u64, events: u64) -> bool {
    usb_xhci_ffi::xhci_controller_open(command, events)
}

#[allow(dead_code)]
pub(crate) fn xhci_controller_halt() -> bool {
    usb_xhci_ffi::xhci_controller_halt()
}

#[allow(dead_code)]
pub(crate) fn xhci_controller_reset_confirmed() -> bool {
    usb_xhci_ffi::xhci_controller_reset_confirmed()
}

#[allow(dead_code)]
pub(crate) fn xhci_event_consume(index: usize, cycle: bool) -> XhciEventCursor {
    usb_xhci_ffi::xhci_event_consume(index, cycle)
}

#[allow(dead_code)]
pub(crate) fn xhci_slot_enable(slot: usize) -> bool {
    usb_xhci_ffi::xhci_slot_enable(slot)
}

#[allow(dead_code)]
pub(crate) fn xhci_slot_address(slot: usize) -> bool {
    usb_xhci_ffi::xhci_slot_address(slot)
}

#[allow(dead_code)]
pub(crate) fn xhci_slot_configure(slot: usize) -> bool {
    usb_xhci_ffi::xhci_slot_configure(slot)
}

#[allow(dead_code)]
pub(crate) fn xhci_slot_disable(slot: usize) -> bool {
    usb_xhci_ffi::xhci_slot_disable(slot)
}

#[allow(dead_code)]
pub(crate) fn xhci_ring_bind(
    q: usize,
    slot: usize,
    ep: usize,
    stream: usize,
    base: u64,
) -> bool {
    usb_xhci_ffi::xhci_ring_bind(q, slot, ep, stream, base)
}

#[allow(dead_code)]
pub(crate) fn xhci_endpoint_halted(slot: usize, ep: usize) -> bool {
    usb_xhci_ffi::xhci_endpoint_halted(slot, ep)
}

#[allow(dead_code)]
pub(crate) fn xhci_endpoint_cancel(slot: usize, ep: usize) -> bool {
    usb_xhci_ffi::xhci_endpoint_cancel(slot, ep)
}

#[allow(dead_code)]
pub(crate) fn xhci_endpoint_reset(slot: usize, ep: usize) -> bool {
    usb_xhci_ffi::xhci_endpoint_reset(slot, ep)
}

#[allow(dead_code)]
pub(crate) fn xhci_endpoint_quiesced(slot: usize, ep: usize) -> bool {
    usb_xhci_ffi::xhci_endpoint_quiesced(slot, ep)
}

#[allow(dead_code)]
pub(crate) fn xhci_endpoint_resume(slot: usize, ep: usize) -> bool {
    usb_xhci_ffi::xhci_endpoint_resume(slot, ep)
}

#[allow(dead_code)]
pub(crate) fn xhci_endpoint_disable(slot: usize, ep: usize) -> bool {
    usb_xhci_ffi::xhci_endpoint_disable(slot, ep)
}

#[allow(dead_code)]
pub(crate) fn xhci_dequeue(q: usize) -> u64 {
    usb_xhci_ffi::xhci_dequeue(q)
}

#[allow(dead_code)]
pub(crate) fn xhci_endpoint_stopped(slot: usize, ep: usize, dequeue_ptr: u64) -> bool {
    usb_xhci_ffi::xhci_endpoint_stopped(slot, ep, dequeue_ptr)
}

#[allow(dead_code)]
pub(crate) fn xhci_submit(q: usize, tds: usize, width: usize) -> XhciPlan {
    usb_xhci_ffi::xhci_submit(q, tds, width)
}

#[allow(dead_code)]
pub(crate) fn xhci_publish(q: usize, first_id: u64) -> bool {
    usb_xhci_ffi::xhci_publish(q, first_id)
}

#[allow(dead_code)]
pub(crate) fn xhci_complete(q: usize, ticket: u64, observed: u64) -> u64 {
    usb_xhci_ffi::xhci_complete(q, ticket, observed)
}

#[allow(dead_code)]
pub(crate) fn xhci_pop_cancelled(q: usize) -> u64 {
    usb_xhci_ffi::xhci_pop_cancelled(q)
}

#[allow(dead_code)]
pub(crate) fn xhci_trb_at(p: XhciPlan, offset: usize) -> XhciTrbPosition {
    usb_xhci_ffi::xhci_trb_at(p, offset)
}

// ============================================================================
// linux_proc_fds: IRQ-safe DerpL Linux FD/OFD, epoll/eventfd & wait4 core
// ============================================================================

#[allow(dead_code)]
pub(crate) fn lpf_fd_alloc(
    table: usize,
    file: usize,
    clo: bool,
    kind: u32,
    initial: u32,
    semaphore: bool,
) -> i32 {
    linux_proc_fds_ffi::lpf_fd_alloc(table, file, clo, kind, initial, semaphore)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_info(table: usize, slot: usize) -> LpfInfo {
    linux_proc_fds_ffi::lpf_fd_info(table, slot)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_dup(table: usize, src: usize, minimum: usize, clo: bool) -> i32 {
    linux_proc_fds_ffi::lpf_fd_dup(table, src, minimum, clo)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_dup2(table: usize, src: usize, dst: usize, last: &mut u32) -> i32 {
    linux_proc_fds_ffi::lpf_fd_dup2(table, src, dst, last)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_dup3(
    table: usize,
    src: usize,
    dst: usize,
    flags: u32,
    last: &mut u32,
) -> i32 {
    linux_proc_fds_ffi::lpf_fd_dup3(table, src, dst, flags, last)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_close(table: usize, slot: usize, last: &mut u32) -> i32 {
    linux_proc_fds_ffi::lpf_fd_close(table, slot, last)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_exec_cloexec(table: usize, closed: &mut LpfClosed) -> i32 {
    linux_proc_fds_ffi::lpf_fd_exec_cloexec(table, closed)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_drain(table: usize, closed: &mut LpfClosed) -> i32 {
    linux_proc_fds_ffi::lpf_fd_drain(table, closed)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_fork(parent: usize, child: usize) -> i32 {
    linux_proc_fds_ffi::lpf_fd_fork(parent, child)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_set_cloexec(table: usize, slot: usize, clo: bool) -> i32 {
    linux_proc_fds_ffi::lpf_fd_set_cloexec(table, slot, clo)
}

#[allow(dead_code)]
pub(crate) fn lpf_epoll_ctl(
    table: usize,
    ep: usize,
    op: u32,
    slot: usize,
    mask: u32,
    data: u64,
) -> i32 {
    linux_proc_fds_ffi::lpf_epoll_ctl(table, ep, op, slot, mask, data)
}

#[allow(dead_code)]
pub(crate) fn lpf_epoll_wait(
    table: usize,
    ep: usize,
    maximum: usize,
    out: &mut LpfBatch,
) -> i32 {
    linux_proc_fds_ffi::lpf_epoll_wait(table, ep, maximum, out)
}

#[allow(dead_code)]
pub(crate) fn lpf_fd_ready(table: usize, slot: usize, bits: u32) -> i32 {
    linux_proc_fds_ffi::lpf_fd_ready(table, slot, bits)
}

#[allow(dead_code)]
pub(crate) fn lpf_eventfd_write(table: usize, slot: usize, amount: u64) -> i32 {
    linux_proc_fds_ffi::lpf_eventfd_write(table, slot, amount)
}

#[allow(dead_code)]
pub(crate) fn lpf_eventfd_read(table: usize, slot: usize, value: &mut u64) -> i32 {
    linux_proc_fds_ffi::lpf_eventfd_read(table, slot, value)
}

#[allow(dead_code)]
pub(crate) fn lpf_timerfd_set(
    table: usize,
    slot: usize,
    deadline: u64,
    interval: u64,
    now: u64,
) -> i32 {
    linux_proc_fds_ffi::lpf_timerfd_set(table, slot, deadline, interval, now)
}

#[allow(dead_code)]
pub(crate) fn lpf_timerfd_poll(
    table: usize,
    slot: usize,
    now: u64,
    consume: bool,
    count: &mut u64,
) -> i32 {
    linux_proc_fds_ffi::lpf_timerfd_poll(table, slot, now, consume, count)
}

#[allow(dead_code)]
pub(crate) fn lpf_clone(parent: i32, id: i32, thread: bool) -> i32 {
    linux_proc_fds_ffi::lpf_clone(parent, id, thread)
}

#[allow(dead_code)]
pub(crate) fn lpf_exit_group(pid: i32, code: u32) -> i32 {
    linux_proc_fds_ffi::lpf_exit_group(pid, code)
}

#[allow(dead_code)]
pub(crate) fn lpf_thread_exiting(pid: i32, tid: i32) -> i32 {
    linux_proc_fds_ffi::lpf_thread_exiting(pid, tid)
}

#[allow(dead_code)]
pub(crate) fn lpf_thread_exit(pid: i32, tid: i32, code: u32) -> i32 {
    linux_proc_fds_ffi::lpf_thread_exit(pid, tid, code)
}

#[allow(dead_code)]
pub(crate) fn lpf_wait4(parent: i32, target: i32, options: u32, status: &mut u32) -> i32 {
    linux_proc_fds_ffi::lpf_wait4(parent, target, options, status)
}

// ============================================================================
// Wave 6: ext4_extent (ext4 bitmap, group counters & extent tree core)
// ============================================================================

#[allow(dead_code)]
pub(crate) type EeCounts = ext4_extent_ffi::Counts;
#[allow(dead_code)]
pub(crate) type EeExtent = ext4_extent_ffi::Extent;
#[allow(dead_code)]
pub(crate) type EeShape = ext4_extent_ffi::Shape;

#[allow(dead_code)]
pub(crate) fn ee_alloc_blocks(group: u32, first: u32, len: u32) -> u64 {
    ext4_extent_ffi::ee_alloc_blocks(group, first, len)
}

#[allow(dead_code)]
pub(crate) fn ee_alloc_inode(group: u32, index: u32) -> u64 {
    ext4_extent_ffi::ee_alloc_inode(group, index)
}

#[allow(dead_code)]
pub(crate) fn ee_free_blocks(ticket: u64) -> bool {
    ext4_extent_ffi::ee_free_blocks(ticket)
}

#[allow(dead_code)]
pub(crate) fn ee_free_inode(ticket: u64) -> bool {
    ext4_extent_ffi::ee_free_inode(ticket)
}

#[allow(dead_code)]
pub(crate) fn ee_counts(group: u32) -> EeCounts {
    ext4_extent_ffi::ee_counts(group)
}

#[allow(dead_code)]
pub(crate) fn ee_lookup(logical: u64) -> EeExtent {
    ext4_extent_ffi::ee_lookup(logical)
}

#[allow(dead_code)]
pub(crate) fn ee_insert_run(logical: u64, physical: u64, len: u64, unwritten: bool) -> bool {
    ext4_extent_ffi::ee_insert_run(logical, physical, len, unwritten)
}

#[allow(dead_code)]
pub(crate) fn ee_split(cut: u64) -> bool {
    ext4_extent_ffi::ee_split(cut)
}

#[allow(dead_code)]
pub(crate) fn ee_truncate(keep: u64) -> bool {
    ext4_extent_ffi::ee_truncate(keep)
}

#[allow(dead_code)]
pub(crate) fn ee_merge_adjacent(logical: u64) -> bool {
    ext4_extent_ffi::ee_merge_adjacent(logical)
}

#[allow(dead_code)]
pub(crate) fn ee_validate_invariants() -> EeShape {
    ext4_extent_ffi::ee_validate_invariants()
}

// ============================================================================
// Wave 6: tcp_state (RFC 9293 TCP FSM, seq/window & RTO/congestion core)
// ============================================================================

#[allow(dead_code)]
pub(crate) type TcpInput = tcp_state_ffi::Input;
#[allow(dead_code)]
pub(crate) type TcpReport = tcp_state_ffi::Report;

#[allow(dead_code)]
pub(crate) fn tcp_open(iss: u32, capacity: u32, backlog: u32, keep_ms: u32, now: u64) -> u64 {
    tcp_state_ffi::tcp_open(iss, capacity, backlog, keep_ms, now)
}

#[allow(dead_code)]
pub(crate) fn tcp_syn(listener: u64, iss: u32, seq: u32, wnd: u32, now: u64) -> u64 {
    tcp_state_ffi::tcp_syn(listener, iss, seq, wnd, now)
}

#[allow(dead_code)]
pub(crate) fn tcp_accept(listener: u64, child: u64) -> bool {
    tcp_state_ffi::tcp_accept(listener, child)
}

#[allow(dead_code)]
pub(crate) fn tcp_inspect(tag: u64) -> TcpReport {
    tcp_state_ffi::tcp_inspect(tag)
}

#[allow(dead_code)]
pub(crate) fn tcp_step(tag: u64, event: TcpInput) -> TcpReport {
    tcp_state_ffi::tcp_step(tag, event)
}

#[allow(dead_code)]
pub(crate) fn tcp_tick(tag: u64, now: u64) -> TcpReport {
    tcp_state_ffi::tcp_tick(tag, now)
}

// ============================================================================
// Wave 6: smp_homes (SMP home admission, wake epochs, IPI & timer core)
// ============================================================================

#[allow(dead_code)]
pub(crate) type SmphResult = smp_homes_ffi::HomeResult;

#[allow(dead_code)]
pub(crate) fn smph_admit(cpu: usize) -> SmphResult {
    smp_homes_ffi::smph_admit(cpu)
}

#[allow(dead_code)]
pub(crate) fn smph_observe(cpu: usize, generation: u64) -> SmphResult {
    smp_homes_ffi::smph_observe(cpu, generation)
}

#[allow(dead_code)]
pub(crate) fn smph_park(cpu: usize, generation: u64, seen: u64) -> SmphResult {
    smp_homes_ffi::smph_park(cpu, generation, seen)
}

#[allow(dead_code)]
pub(crate) fn smph_resume(cpu: usize, generation: u64) -> SmphResult {
    smp_homes_ffi::smph_resume(cpu, generation)
}

#[allow(dead_code)]
pub(crate) fn smph_wake(cpu: usize, generation: u64) -> SmphResult {
    smp_homes_ffi::smph_wake(cpu, generation)
}

#[allow(dead_code)]
pub(crate) fn smph_quiesce(cpu: usize, generation: u64) -> SmphResult {
    smp_homes_ffi::smph_quiesce(cpu, generation)
}

#[allow(dead_code)]
pub(crate) fn smph_retire(cpu: usize, generation: u64) -> SmphResult {
    smp_homes_ffi::smph_retire(cpu, generation)
}

#[allow(dead_code)]
pub(crate) fn smph_task_begin(cpu: usize, generation: u64) -> SmphResult {
    smp_homes_ffi::smph_task_begin(cpu, generation)
}

#[allow(dead_code)]
pub(crate) fn smph_finish(cpu: usize, generation: u64, ticket: u64) -> SmphResult {
    smp_homes_ffi::smph_finish(cpu, generation, ticket)
}

#[allow(dead_code)]
pub(crate) fn smph_schedule(cpu: usize, generation: u64, now: u64, delay: u64) -> SmphResult {
    smp_homes_ffi::smph_schedule(cpu, generation, now, delay)
}

#[allow(dead_code)]
pub(crate) fn smph_cancel(cpu: usize, generation: u64, ticket: u64) -> SmphResult {
    smp_homes_ffi::smph_cancel(cpu, generation, ticket)
}

#[allow(dead_code)]
pub(crate) fn smph_next_deadline(cpu: usize, generation: u64) -> SmphResult {
    smp_homes_ffi::smph_next_deadline(cpu, generation)
}

#[allow(dead_code)]
pub(crate) fn smph_pop_expired(cpu: usize, generation: u64, now: u64) -> SmphResult {
    smp_homes_ffi::smph_pop_expired(cpu, generation, now)
}

// ============================================================================
// Wave 6: nvidia_channel (NVIDIA GPFIFO, timeline fences & scanout quarantine)
// ============================================================================

#[allow(dead_code)]
pub(crate) type NvcReservation = nvidia_channel_ffi::Reservation;
#[allow(dead_code)]
pub(crate) type NvcState = nvidia_channel_ffi::State;

#[allow(dead_code)]
pub(crate) fn nvc_open(capacity: u32) -> u64 {
    nvidia_channel_ffi::nvc_open(capacity)
}

#[allow(dead_code)]
pub(crate) fn nvc_reserve(epoch: u64, queue: usize, entries: u32) -> NvcReservation {
    nvidia_channel_ffi::nvc_reserve(epoch, queue, entries)
}

#[allow(dead_code)]
pub(crate) fn nvc_import(epoch: u64, tag: u64) -> bool {
    nvidia_channel_ffi::nvc_import(epoch, tag)
}

#[allow(dead_code)]
pub(crate) fn nvc_attach(epoch: u64, queue: usize, ticket: u64, tag: u64) -> bool {
    nvidia_channel_ffi::nvc_attach(epoch, queue, ticket, tag)
}

#[allow(dead_code)]
pub(crate) fn nvc_commit(epoch: u64, queue: usize, ticket: u64) -> u32 {
    nvidia_channel_ffi::nvc_commit(epoch, queue, ticket)
}

#[allow(dead_code)]
pub(crate) fn nvc_abort(epoch: u64, queue: usize, ticket: u64) -> bool {
    nvidia_channel_ffi::nvc_abort(epoch, queue, ticket)
}

#[allow(dead_code)]
pub(crate) fn nvc_complete(epoch: u64, queue: usize, sequence: u32, raw_get: u32) -> bool {
    nvidia_channel_ffi::nvc_complete(epoch, queue, sequence, raw_get)
}

#[allow(dead_code)]
pub(crate) fn nvc_scanout_pin(epoch: u64, tag: u64) -> u64 {
    nvidia_channel_ffi::nvc_scanout_pin(epoch, tag)
}

#[allow(dead_code)]
pub(crate) fn nvc_scanout_release(
    epoch: u64,
    tag: u64,
    cookie: u64,
    acknowledged: bool,
) -> bool {
    nvidia_channel_ffi::nvc_scanout_release(epoch, tag, cookie, acknowledged)
}

#[allow(dead_code)]
pub(crate) fn nvc_unpin(epoch: u64, tag: u64) -> bool {
    nvidia_channel_ffi::nvc_unpin(epoch, tag)
}

#[allow(dead_code)]
pub(crate) fn nvc_stop(epoch: u64) -> bool {
    nvidia_channel_ffi::nvc_stop(epoch)
}

#[allow(dead_code)]
pub(crate) fn nvc_fault(epoch: u64, queue: usize) -> bool {
    nvidia_channel_ffi::nvc_fault(epoch, queue)
}

#[allow(dead_code)]
pub(crate) fn nvc_begin_retirement(epoch: u64) -> bool {
    nvidia_channel_ffi::nvc_begin_retirement(epoch)
}

#[allow(dead_code)]
pub(crate) fn nvc_finish_reset(epoch: u64, dma_fenced: bool) -> bool {
    nvidia_channel_ffi::nvc_finish_reset(epoch, dma_fenced)
}

#[allow(dead_code)]
pub(crate) fn nvc_snapshot(epoch: u64, queue: usize) -> NvcState {
    nvidia_channel_ffi::nvc_snapshot(epoch, queue)
}

// ============================================================================
// Wave 7: win64_tls_fls (Per-PID Win64 TLS/FLS slots, generations & callbacks)
// ============================================================================

#[allow(unused_imports)]
pub(crate) use win64_tls_fls_ffi::{
    FlsCallbacks as WflsCallbacks, WFLS_SLOTS, WTLS_MAX_PROCS, WTLS_SLOTS,
    wfls_alloc, wfls_clear_thread, wfls_fallback_get, wfls_fallback_set, wfls_free, wfls_reset,
    wfls_retire_process, wfls_slot_callback, wfls_slot_gen, wfls_snapshot_callbacks,
    wfls_take_fallback, wtls_alloc, wtls_free, wtls_is_allocated, wtls_reset, wtls_retire_process,
};

// ============================================================================
// Wave 7: win64_user_objects (Win64 WindowStation/Desktop handles & Win32 timers)
// ============================================================================

#[allow(unused_imports)]
pub(crate) use win64_user_objects_ffi::{
    WMM_MAX_TIMERS, WUE_ACCEL_BASE, WUE_MAX_ACCELS, WUE_MAX_AFFINITY, WUE_MAX_CLIP_LISTENERS,
    WUE_MAX_CREDS, WUE_MAX_HOTKEYS, WUO_CREATE_DESKTOP, WUO_DESKTOP_ALL, WUO_HANDLE_BASE,
    WUO_HANDLE_END, WUO_MAX_HANDLES, WUO_MAX_OBJECTS, WUO_MAX_TIMERS, WUO_READ_CONTROL,
    WUO_SESSION_STATION_ACCESS, WUO_STATION_ALL, WUO_WRITE_DAC, WUO_WRITE_OWNER, WmmDueEvent,
    WueCredSlot, WuoCloseResult, WuoCreateResult, WuoHandleInfo, WuoProbe, WuoRetireResult,
    WutDueStatus, WutPeekResult, wmm_begin_period, wmm_end_period, wmm_kill_event, wmm_min_period,
    wmm_poll_due, wmm_reset, wmm_set_event, wue_accel_create, wue_accel_destroy, wue_accel_valid,
    wue_affinity_get, wue_affinity_remove, wue_affinity_set, wue_clip_add, wue_clip_has,
    wue_clip_remove, wue_cred_delete, wue_cred_find, wue_cred_write, wue_hotkey_register,
    wue_hotkey_retire_pid, wue_hotkey_unregister, wue_reset, wuo_check_access, wuo_close,
    wuo_commit_create, wuo_expand_access, wuo_probe_create, wuo_query_handle, wuo_reset,
    wuo_retire_process, wuo_select, wuo_station, wut_due_status, wut_has_active, wut_kill_timer,
    wut_peek_due, wut_reset, wut_retire_timers, wut_set_timer,
};

// ============================================================================
// Wave 7: win64_sync_timers (Win64 Waitable Timers & Threadpool Work/Timer/Wait)
// ============================================================================

#[allow(unused_imports)]
pub(crate) use win64_sync_timers_ffi::{
    WST_MAX_POOL_TIMERS, WST_MAX_POOL_WAITS, WST_MAX_POOL_WORK, WST_MAX_WAITABLE_TIMERS,
    WST_POOL_HANDLE_BASE, WtmArmResult, WtmDueBatch, WtpJob, WtpWaitProbe, wtm_advance_periodic,
    wtm_arm, wtm_armed_count, wtm_cancel, wtm_compute_deadline_ns, wtm_forget, wtm_poll_due,
    wtm_register, wtm_reset_all, wtp_timer_cancel, wtp_timer_close, wtp_timer_create,
    wtp_timer_finish, wtp_timer_is_set, wtp_timer_set, wtp_timer_state, wtp_timer_try_fire,
    wtp_wait_cancel, wtp_wait_claim, wtp_wait_close, wtp_wait_create, wtp_wait_finish,
    wtp_wait_is_busy, wtp_wait_probe, wtp_wait_set, wtp_work_cancel_pending, wtp_work_claim,
    wtp_work_close, wtp_work_create, wtp_work_finish, wtp_work_is_busy, wtp_work_submit,
};

// ============================================================================
// Wave 7: win64_scm (Win64 Service Control Manager handles & service state)
// ============================================================================

#[allow(unused_imports)]
pub(crate) use win64_scm_ffi::{
    WSCM_ACCEPT_STOP, WSCM_CONTROL_INTERROGATE, WSCM_CONTROL_STOP, WSCM_DEMAND_START,
    WSCM_ERR_ALREADY_RUNNING, WSCM_ERR_DOES_NOT_EXIST, WSCM_ERR_INSUFFICIENT_BUFFER,
    WSCM_ERR_INVALID_CONTROL, WSCM_ERR_INVALID_HANDLE, WSCM_ERR_INVALID_LEVEL,
    WSCM_ERR_INVALID_PARAMETER, WSCM_ERR_NOT_ACTIVE, WSCM_ERROR_NORMAL, WSCM_HANDLE_BASE,
    WSCM_MAX_HANDLES, WSCM_MAX_SERVICES, WSCM_SERVICE_RUNNING, WSCM_SERVICE_STOPPED,
    WSCM_STEAM_SERVICE_ID, WSCM_WIN32_OWN_PROCESS, WscmStatus, WscmStatusProcess,
    WscmStatusResult, wscm_close_handle, wscm_control_service, wscm_open_manager,
    wscm_open_service, wscm_query_status, wscm_query_status_ex, wscm_reset, wscm_service_id,
    wscm_set_running, wscm_start_service,
};

// ============================================================================
// Wave 7: win64_thread_suspend (Win64 thread suspension & context snapshots)
// ============================================================================

#[allow(unused_imports)]
pub(crate) use win64_thread_suspend_ffi::{
    WTH_ERR_INVALID_HANDLE, WTH_ERR_SUSPEND_LIMIT, WTH_MAX_SUSPEND_COUNT, WTH_MAX_THREADS,
    WthResumeResult, WthSnapshot, wth_bind_stack, wth_enter_park, wth_is_suspended, wth_leave_park,
    wth_register, wth_reset, wth_resume, wth_retire_process, wth_snapshot, wth_suspend,
    wth_unregister,
};

// ============================================================================
// Wave 8: win64_dir_scan (Unified FindFirstFile* & NtQueryDirectoryFile* FSM)
// ============================================================================

#[allow(unused_imports)]
pub(crate) use win64_dir_scan_ffi::{
    WDS_HANDLE_BASE, WDS_KIND_FIND, WDS_KIND_NT_DIR, WDS_MAX_SCANS, WdsCloseResult, WdsCursor,
    WdsOpenResult, wds_active_count, wds_advance, wds_close, wds_close_owner, wds_open_find,
    wds_open_or_restart_dir, wds_peek, wds_reset,
};
