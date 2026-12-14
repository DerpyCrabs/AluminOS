//! Safe Rust bridge to formally verified freestanding DerpL kernel modules.
//!
//! All `unsafe` FFI declarations and `extern "C"` trampolines are isolated here
//! so kernel consumers (e.g. `win64_sysinfo_fs`) remain `#![forbid(unsafe_code)]`.

#[allow(dead_code, non_camel_case_types)]
mod scheduler_sync_ffi {
    include!(concat!(env!("OUT_DIR"), "/scheduler_sync_ffi.rs"));
}

#[allow(dead_code, non_camel_case_types)]
mod win64_net_io_ffi {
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

pub(crate) use scheduler_sync_ffi::Apc;
pub(crate) use win64_net_io_ffi::{Packet as IocpPacket, Spans as WnioSpans};
#[allow(unused_imports)]
pub(crate) use page_cache_ffi::CacheStats as PageCacheStats;
pub(crate) use va_folio_ffi::{Budget as VfBudget, Va as VfVa};
pub(crate) use win64_pipes_ffi::{Exit as WpipeExit, Target as WpipeTarget};
pub(crate) use dma_rings_ffi::{RxFrame as DmaRxFrame, RxState as DmaRxState};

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

pub(crate) fn apc_attach(slot: usize, owner: u64) -> bool {
    scheduler_sync_ffi::alum_apc_attach(slot, owner)
}

pub(crate) fn apc_queue(slot: usize, owner: u64, item: Apc) -> bool {
    scheduler_sync_ffi::alum_apc_queue(slot, owner, item)
}

pub(crate) fn apc_retire(slot: usize, owner: u64) -> bool {
    scheduler_sync_ffi::alum_apc_retire(slot, owner)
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

#[allow(dead_code)]
pub(crate) fn wnio_send_cursor(sent: u32, total: u32, queued: u32, window: u32) -> Option<u32> {
    let next = win64_net_io_ffi::wnio_send_cursor(sent, total, queued, window);
    (next != u32::MAX).then_some(next)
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
