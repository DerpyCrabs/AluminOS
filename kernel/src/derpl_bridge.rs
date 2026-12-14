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

pub(crate) use scheduler_sync_ffi::Apc;
pub(crate) use win64_net_io_ffi::{Packet as IocpPacket, Spans as WnioSpans};
#[allow(unused_imports)]
pub(crate) use page_cache_ffi::CacheStats as PageCacheStats;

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
    // SAFETY: `alum_apc_attach` is a freestanding DerpL C export taking scalars.
    unsafe { scheduler_sync_ffi::alum_apc_attach(slot, owner) }
}

pub(crate) fn apc_queue(slot: usize, owner: u64, item: Apc) -> bool {
    // SAFETY: `alum_apc_queue` is a freestanding DerpL C export taking scalars and repr(C) Apc.
    unsafe { scheduler_sync_ffi::alum_apc_queue(slot, owner, item) }
}

pub(crate) fn apc_retire(slot: usize, owner: u64) -> bool {
    // SAFETY: `alum_apc_retire` is a freestanding DerpL C export taking scalars.
    unsafe { scheduler_sync_ffi::alum_apc_retire(slot, owner) }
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
// win64_net_io: IRQ-masked wrappers around verified IOCP & scatter/stream math
// ============================================================================

pub(crate) fn iocp_create(id: u64, wake: u64) -> u32 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        win64_net_io_ffi::wnio_create(id, wake)
    })
}

pub(crate) fn iocp_destroy(id: u64) -> u32 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        win64_net_io_ffi::wnio_destroy(id)
    })
}

pub(crate) fn iocp_post(id: u64, packet: IocpPacket) -> Result<u64, u32> {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        let mut wake = 0u64;
        let rc = win64_net_io_ffi::wnio_post(id, packet, &mut wake);
        if rc == 0 { Ok(wake) } else { Err(rc) }
    })
}

pub(crate) fn iocp_dequeue(id: u64) -> Result<(IocpPacket, u64), u32> {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        let mut packet = IocpPacket {
            key: 0,
            over: 0,
            bytes: 0,
            error: 0,
        };
        let mut wake = 0u64;
        let rc = win64_net_io_ffi::wnio_dequeue(id, &mut packet, &mut wake);
        if rc == 0 { Ok((packet, wake)) } else { Err(rc) }
    })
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
// page_cache: IRQ-masked wrappers around verified extent/epoch/FlushTicket core
// ============================================================================

pub(crate) const PC_OK: i32 = 0;
pub(crate) const PC_FULL: i32 = 3;
pub(crate) const PC_INVALID: i32 = 4;
pub(crate) const PC_IO: i32 = 5;

pub(crate) fn pc_write(key: u64, offset: u64, len: usize, base: u64) -> i32 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        page_cache_ffi::pc_write(key, offset, len, base)
    })
}

pub(crate) fn pc_truncate(key: u64, eof: u64) -> i32 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        page_cache_ffi::pc_truncate(key, eof)
    })
}

pub(crate) fn pc_rename(src: u64, dst: u64) -> i32 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        page_cache_ffi::pc_rename(src, dst)
    })
}

pub(crate) fn pc_discard(key: u64) -> i32 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        page_cache_ffi::pc_discard(key)
    })
}

pub(crate) fn pc_epoch(layer: u32) -> u64 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        page_cache_ffi::pc_epoch(layer)
    })
}

pub(crate) fn pc_invalidate(mask: u32) {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        page_cache_ffi::pc_invalidate(mask)
    });
}

#[allow(dead_code)]
pub(crate) fn pc_stats() -> PageCacheStats {
    crate::arch::runtime::with_local_interrupts_masked(|| page_cache_ffi::pc_stats())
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
