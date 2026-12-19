//! Rust bindings for DerpL kernel modules.
//!
//! All `unsafe` FFI declarations and `extern "C"` trampolines are isolated here
//! so kernel consumers (e.g. `win64_sysinfo_fs`) remain `#![forbid(unsafe_code)]`.

macro_rules! bindings {
    ($($module:ident),+ $(,)?) => {
        $(
            #[allow(dead_code, non_camel_case_types)]
            mod $module {
                include!(concat!(env!("OUT_DIR"), "/", stringify!($module), ".rs"));
            }
        )+
    };
}

bindings! {
    thread_lifecycle_ffi, dma_leases_ffi, scheduler_sync_ffi, page_cache_ffi, va_folio_ffi,
    win64_pipes_ffi, dma_rings_ffi, vfs_journal_ffi, gpu_fence_ffi, win64_window_ffi,
    mem_frames_ffi, win64_audio_ring_ffi, wifi_station_ffi, win64_sync_objects_ffi, win64_jobs_ffi,
    intel_mem_ffi, desktop_window_ffi, browser_session_ffi, win64_registry_ffi,
    win64_heap_slab_ffi, usb_xhci_ffi, ext4_extent_ffi, tcp_state_ffi, smp_homes_ffi,
    nvidia_channel_ffi, linux_proc_fds_ffi, win64_tls_fls_ffi, win64_user_objects_ffi,
    win64_sync_timers_ffi, win64_scm_ffi, win64_thread_suspend_ffi, win64_dir_scan_ffi,
}

#[allow(dead_code, non_camel_case_types)]
pub(crate) mod win64_net_io_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_net_io_ffi.rs"));
}

// Select the safe operations explicitly so generated raw modules and common type names stay scoped.
#[allow(unused)]
pub(crate) use {
    thread_lifecycle_ffi::{
        thl_prepare, thl_replace_stack, thl_view, thl_publish, thl_abort, thl_install_handle,
        thl_promote, thl_exit, thl_retire_handle, thl_release, thl_take_stack, thl_pop_stack,
        thl_claim_tls, thl_retire,
    },
    dma_leases_ffi::{
        dma_lease_acquire, dma_lease_clean, dma_lease_handoff, dma_lease_complete, dma_lease_invalidate,
        dma_lease_retire,
    },
    scheduler_sync_ffi::{Apc, Entity as SchedEntity, WakeList as SchedWakeList},
    win64_net_io_ffi::{
        Packet as IocpPacket, Spans as WnioSpans, wnio_open_socket, wnio_set_modes, wnio_bind_port,
        wnio_change, wnio_cancel_io, wnio_retire_thread, wnio_retire_process, wnio_close_socket,
    },
    page_cache_ffi::{
        CacheStats as PageCacheStats, pc_write, pc_truncate, pc_rename, pc_discard, pc_epoch,
        pc_invalidate, pc_stats,
    },
    va_folio_ffi::{
        Budget as VfBudget, Va as VfVa, vf_size_class, vf_generation, vf_alloc_fast, vf_alloc_refill,
        vf_register_chunk, vf_heap_alloc, vf_heap_release, vf_finish, vf_try_free_release,
        vf_try_decommit, vf_try_recommit, vf_try_query, vf_reset_process, vf_budget,
    },
    win64_pipes_ffi::{
        Completion as WpipeCompletion, Create as WpipeCreate, Exit as WpipeExit, Info as WpipeInfo,
        Request as WpipeRequest, Step as WpipeStep, Target as WpipeTarget, wpipe_init_primary,
        wpipe_process_target, wpipe_close_process_handle, wpipe_process_wait_event,
        wpipe_register_thread, wpipe_thread_cancelled, wpipe_next_cancelled, wpipe_mark_child_exited,
        wpipe_terminate_process_handle, wpipe_retire_thread, wpipe_retire_pipe_io, wpipe_reap_child,
        wpipe_disconnect_pipe, wpipe_pipe_info, wpipe_configure_pipe, wpipe_close_pipe, wpipe_cancel_io,
        wpipe_progress, wpipe_io_status, wpipe_claim, wpipe_ack, wpipe_notification_modes,
        wpipe_sync_step,
    },
    dma_rings_ffi::{
        NvmeReceipt as DmaNvmeReceipt, RxFrame as DmaRxFrame, RxState as DmaRxState,
        Ticket as DmaBlockTicket, TxReceipt as DmaTxReceipt, dma_rx_open, dma_rx_state, dma_rx_insert,
        dma_rx_release_to, dma_rx_expire, dma_rx_close, dma_rx_pop, dma_tx_open, dma_tx_submit,
        dma_tx_publish, dma_tx_report, dma_tx_stop, dma_tx_pop, dma_nv_open, dma_nv_submit,
        dma_nv_publish, dma_nv_complete, dma_nv_stop, dma_nv_drain, dma_block_open, dma_block_submit,
        dma_block_take, dma_block_finish, dma_block_poll, dma_block_close,
    },
    vfs_journal_ffi::{
        Epochs as VjEpochs, Journal as VjJournal, Node as VjNode, Pair as VjPair, vj_begin_commit,
        vj_body_durable, vj_checkpoint, vj_claim, vj_close, vj_commit_durable, vj_dirty, vj_forget,
        vj_get, vj_inspect, vj_lock, vj_materialize, vj_open, vj_put, vj_quarantine, vj_reap, vj_start,
        vj_track, vj_unlink, vj_unpin, vj_read, vj_io_failure, vj_order, vj_reserve, vj_release,
        vj_epoch_bump, vj_epoch_read,
    },
    gpu_fence_ffi::{
        FenceState as GfFenceState, gf_device_open, gf_bo_register, gf_bo_retire_request,
        gf_bo_pop_reclaim, gf_submit_begin, gf_submit_attach_bo, gf_submit_abort, gf_submit_commit,
        gf_fence_advance, gf_fence_snapshot, gf_fence_fast_poll, gf_fence_wait, gf_scanout_present,
        gf_scanout_vblank, gf_device_poison, gf_device_drain, gf_idle_deadline,
    },
    win64_window_ffi::{
        Bounds as WwBounds, Info as WwInfo, Input as WwInput, Layout as WwLayout, Message as WwMessage,
        Rect as WwRect, ww_create_window, ww_bind_native, ww_hwnd_for_native, ww_info,
        ww_destroy_window, ww_retire_thread, ww_retire_process, ww_pop_retired_native, ww_set_parent,
        ww_set_z_order, ww_raise, ww_next_top, ww_set_visible, ww_set_foreground, ww_set_focus,
        ww_set_capture, ww_input, ww_set_bounds, ww_hit_test_top, ww_subsurface_clip,
        ww_subsurface_layout, ww_set_dirty, ww_get_queue_status, ww_ensure_queue, ww_has_queue,
        ww_post_thread_message, ww_peek_thread_message,
    },
    mem_frames_ffi::{
        Counts as MfCounts, Mapping as MfMapping, Section as MfSection, mf_configure, mf_register,
        mf_unregister, mf_quarantine, mf_restore, mf_counts, mf_pin, mf_unpin, mf_section_create,
        mf_section_duplicate, mf_section_close, mf_section_query, mf_pop_section, mf_map, mf_map_view,
        mf_lookup, mf_unmap_begin, mf_retire_process, mf_shootdown_ack, mf_pop_reclaimable,
    },
    win64_audio_ring_ffi::{
        Header as WaHeader, Snapshot as WaSnapshot, Span as WaSpan, wa_initialize, wa_state,
        wa_get_buffer, wa_release_buffer, wa_begin_read, wa_finish_read, wa_start, wa_stop, wa_reset,
        wa_close, wa_wave_prepare, wa_wave_unprepare, wa_wave_write, wa_wave_query, wa_wave_complete,
        wa_wave_reset, wa_wave_close, wa_wave_take_done,
    },
    wifi_station_ffi::{
        BaBinding as WstBaBinding, wst_begin, wst_phase, wst_authenticated, wst_associated,
        wst_notification, wst_associated_beacon, wst_expire, wst_m1, wst_m3, wst_authorize, wst_rekey,
        wst_rx, wst_floor, wst_ba_reserve, wst_ba_bind, wst_ba_lookup, wst_ba_release, wst_disconnect,
        wst_finish,
    },
    win64_sync_objects_ffi::{
        Create as WsCreate, Handles as WsHandles, Poll as WsPoll, Wakes as WsWakes, WS_HANDLES,
        WS_OBJECTS, WS_WAITERS, ws_create, ws_open_named, ws_duplicate_handle, ws_pin_registered,
        ws_query_thread, ws_probe_wait, ws_arm_wait, ws_finish_wait, ws_close_handle, ws_retire_process,
        ws_set_event, ws_pulse_event, ws_reset_event, ws_release_mutex, ws_release_semaphore,
        ws_complete_thread,
    },
    win64_jobs_ffi::{
        Info as WjInfo, JobList as WjJobList, Limits as WjLimits, Notice as WjNotice, wj_reset,
        wj_create, wj_duplicate, wj_set_limits, wj_query, wj_process, wj_contains, wj_associate,
        wj_assign, wj_start, wj_terminate, wj_close, wj_pop_kill_pid, wj_pop_notice, wj_retire_process,
        wj_reserve, wj_publish, wj_rollback, wj_release, wj_release_thread,
    },
    intel_mem_ffi::{
        Completion as ImCompletion, Descriptor as ImDescriptor, Plan as ImPlan, Reply as ImReply,
        Request as ImRequest, State as ImState, Va as ImVa, Word as ImWord, im_va_open, im_va_claim,
        im_va_release, im_va_drain_owner, im_va_stop, im_va_drain, im_ct_open, im_ct_send, im_ct_word,
        im_ct_receive, im_ct_poll, im_ct_stop, im_ct_drain,
    },
    desktop_window_ffi::{
        DW_DESKTOP, DW_EXCLUSIVE, DW_REQUESTED, DW_RESTORING, dw_scanout, dw_claim, dw_resolve,
        dw_release, dw_queue_resume, dw_resume_pending, dw_restored, dw_register, dw_unregister,
        dw_client, dw_visible, dw_parent, dw_shell, dw_focus, dw_relative, dw_grab, dw_defer_grab,
        dw_take_grab, dw_buttons, dw_lose_input, dw_input_time, dw_input, dw_epoch, dw_pending_input,
        dw_drained, dw_request_close, dw_take_close, dw_pending, dw_commit, dw_match, dw_finish,
        dw_next, dw_chain_open, dw_publish, dw_retire, dw_reject, dw_status, dw_presented, dw_sdl_start,
        dw_sdl_installed, dw_application, dw_sdl_stop, dw_sdl_stopped, dw_stopping, dw_shutdown,
        dw_can_retire,
    },
    browser_session_ffi::{
        Damage as BsDamage, Frame as BsFrame, Info as BsInfo, Presentation as BsPresentation,
        Seat as BsSeat, Surface as BsSurface, bs_surface_create, bs_surface_info, bs_surface_configure,
        bs_surface_destroy, bs_workspace_switch, bs_input_state, bs_focus, bs_pointer_target,
        bs_capture, bs_drag_move, bs_release_capture, bs_producer_start, bs_shutdown_begin,
        bs_producer_join, bs_can_retire_gpu, bs_frame_request, bs_next_deadline, bs_frame_take,
        bs_present_complete,
    },
    win64_registry_ffi::{
        KeyInfo as WregKeyInfo, wreg_open_key, wreg_resolve, wreg_close_key, wreg_retire_process,
        wreg_mutate, wreg_delete_key, wreg_rename_key, wreg_watch, wreg_pop_signal_event, wreg_epoch,
        wreg_dirty, wreg_mark_persisted, wreg_clear_session,
    },
    win64_heap_slab_ffi::{
        Pointer as WhPointer, Update as WhUpdate, wh_size_class, wh_generation, wh_chunk_register,
        wh_chunk_lookup, wh_chunk_retire, wh_subpage_claim, wh_subpage_release, wh_validate_ptr,
        wh_contains_range, wh_slot_alloc, wh_slot_free, wh_slot_recycle, wh_reset_process,
    },
    usb_xhci_ffi::{
        EventCursor as XhciEventCursor, Plan as XhciPlan, TrbPosition as XhciTrbPosition,
        xhci_controller_open, xhci_controller_halt, xhci_controller_reset_confirmed, xhci_event_consume,
        xhci_slot_enable, xhci_slot_address, xhci_slot_configure, xhci_slot_disable, xhci_ring_bind,
        xhci_endpoint_halted, xhci_endpoint_cancel, xhci_endpoint_reset, xhci_endpoint_quiesced,
        xhci_endpoint_resume, xhci_endpoint_disable, xhci_dequeue, xhci_endpoint_stopped, xhci_submit,
        xhci_publish, xhci_complete, xhci_pop_cancelled, xhci_trb_at,
    },
    ext4_extent_ffi::{
        EE_MAX_GROUPS, EE_MAX_SLOTS, Counts as EeCounts, Extent as EeExtent, Shape as EeShape,
        ee_alloc_blocks, ee_alloc_inode, ee_free_blocks, ee_free_inode, ee_counts, ee_lookup,
        ee_insert_run, ee_split, ee_truncate, ee_merge_adjacent, ee_validate_invariants,
    },
    tcp_state_ffi::{
        Input as TcpInput, Report as TcpReport, tcp_open, tcp_syn, tcp_accept, tcp_inspect, tcp_step,
        tcp_tick,
    },
    smp_homes_ffi::{
        HomeResult as SmphResult, smph_admit, smph_observe, smph_park, smph_resume, smph_wake,
        smph_quiesce, smph_retire, smph_task_begin, smph_finish, smph_schedule, smph_cancel,
        smph_next_deadline, smph_pop_expired,
    },
    nvidia_channel_ffi::{
        Reservation as NvcReservation, State as NvcState, nvc_open, nvc_reserve, nvc_import, nvc_attach,
        nvc_commit, nvc_abort, nvc_complete, nvc_scanout_pin, nvc_scanout_release, nvc_unpin, nvc_stop,
        nvc_fault, nvc_begin_retirement, nvc_finish_reset, nvc_snapshot,
    },
    linux_proc_fds_ffi::{
        Batch as LpfBatch, Closed as LpfClosed, Info as LpfInfo, lpf_fd_alloc, lpf_fd_info, lpf_fd_dup,
        lpf_fd_dup2, lpf_fd_dup3, lpf_fd_close, lpf_fd_exec_cloexec, lpf_fd_drain, lpf_fd_fork,
        lpf_fd_set_cloexec, lpf_epoll_ctl, lpf_epoll_wait, lpf_fd_ready, lpf_eventfd_write,
        lpf_eventfd_read, lpf_timerfd_set, lpf_timerfd_poll, lpf_clone, lpf_exit_group,
        lpf_thread_exiting, lpf_thread_exit, lpf_wait4,
    },
    win64_tls_fls_ffi::{
        FlsCallbacks as WflsCallbacks, WFLS_SLOTS, WTLS_MAX_PROCS, WTLS_SLOTS, wfls_alloc,
        wfls_clear_thread, wfls_fallback_get, wfls_fallback_set, wfls_free, wfls_reset,
        wfls_retire_process, wfls_slot_callback, wfls_slot_gen, wfls_snapshot_callbacks,
        wfls_take_fallback, wtls_alloc, wtls_free, wtls_is_allocated, wtls_reset, wtls_retire_process,
    },
    win64_user_objects_ffi::{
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
    },
    win64_sync_timers_ffi::{
        WST_MAX_POOL_TIMERS, WST_MAX_POOL_WAITS, WST_MAX_POOL_WORK, WST_MAX_WAITABLE_TIMERS,
        WST_POOL_HANDLE_BASE, WtmArmResult, WtmDueBatch, WtpJob, WtpWaitProbe, wtm_advance_periodic,
        wtm_arm, wtm_armed_count, wtm_cancel, wtm_compute_deadline_ns, wtm_forget, wtm_poll_due,
        wtm_register, wtm_reset_all, wtp_timer_cancel, wtp_timer_close, wtp_timer_create,
        wtp_timer_finish, wtp_timer_is_set, wtp_timer_set, wtp_timer_state, wtp_timer_try_fire,
        wtp_wait_cancel, wtp_wait_claim, wtp_wait_close, wtp_wait_create, wtp_wait_finish,
        wtp_wait_is_busy, wtp_wait_probe, wtp_wait_set, wtp_work_cancel_pending, wtp_work_claim,
        wtp_work_close, wtp_work_create, wtp_work_finish, wtp_work_is_busy, wtp_work_submit,
    },
    win64_scm_ffi::{
        WSCM_ACCEPT_STOP, WSCM_CONTROL_INTERROGATE, WSCM_CONTROL_STOP, WSCM_DEMAND_START,
        WSCM_ERR_ALREADY_RUNNING, WSCM_ERR_DOES_NOT_EXIST, WSCM_ERR_INSUFFICIENT_BUFFER,
        WSCM_ERR_INVALID_CONTROL, WSCM_ERR_INVALID_HANDLE, WSCM_ERR_INVALID_LEVEL,
        WSCM_ERR_INVALID_PARAMETER, WSCM_ERR_NOT_ACTIVE, WSCM_ERROR_NORMAL, WSCM_HANDLE_BASE,
        WSCM_MAX_HANDLES, WSCM_MAX_SERVICES, WSCM_SERVICE_RUNNING, WSCM_SERVICE_STOPPED,
        WSCM_STEAM_SERVICE_ID, WSCM_WIN32_OWN_PROCESS, WscmStatus, WscmStatusProcess, WscmStatusResult,
        wscm_close_handle, wscm_control_service, wscm_open_manager, wscm_open_service,
        wscm_query_status, wscm_query_status_ex, wscm_reset, wscm_service_id, wscm_set_running,
        wscm_start_service,
    },
    win64_thread_suspend_ffi::{
        WTH_ERR_INVALID_HANDLE, WTH_ERR_SUSPEND_LIMIT, WTH_MAX_SUSPEND_COUNT, WTH_MAX_THREADS,
        WthResumeResult, WthSnapshot, wth_bind_stack, wth_enter_park, wth_is_suspended, wth_leave_park,
        wth_register, wth_reset, wth_resume, wth_retire_process, wth_snapshot, wth_suspend,
        wth_unregister,
    },
    win64_dir_scan_ffi::{
        WDS_HANDLE_BASE, WDS_KIND_FIND, WDS_KIND_NT_DIR, WDS_MAX_SCANS, WdsCloseResult, WdsCursor,
        WdsOpenResult, wds_active_count, wds_advance, wds_close, wds_close_owner, wds_open_find,
        wds_open_or_restart_dir, wds_peek, wds_reset,
    },
};

/// Non-returning trap entry for DerpL libraries.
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

/// Zeroed DerpL allocator backed directly by `crate::HEAP`.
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

/// Releases blocks returned by `derp_kernel_alloc`.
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

/// Kernel-heap `aligned_alloc` for DerpL dynamic modules, independent of userspace `mlibc`.
#[unsafe(no_mangle)]
pub extern "C" fn derp_aligned_alloc(align: usize, size: usize) -> *mut u8 {
    let align = align.max(16);
    if !align.is_power_of_two() {
        return core::ptr::null_mut();
    }
    let Some(total) = align.checked_add(size.max(1)) else {
        return core::ptr::null_mut();
    };
    let Ok(layout) = core::alloc::Layout::from_size_align(total, align) else {
        return core::ptr::null_mut();
    };
    // SAFETY: `total > 0` and `layout` is valid; header `[total, align]` sits in `[base, user)`.
    unsafe {
        let base = alloc::alloc::alloc(layout);
        if base.is_null() {
            return core::ptr::null_mut();
        }
        let user = base.add(align);
        user.sub(16).cast::<[usize; 2]>().write([total, align]);
        user
    }
}

/// Kernel-heap `free` paired with `derp_aligned_alloc` / `derp_realloc`.
#[unsafe(no_mangle)]
pub extern "C" fn derp_free(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` was returned by `derp_aligned_alloc` / `derp_realloc` with `[total, align]` at `ptr - 16`.
    unsafe {
        let [total, align] = ptr.sub(16).cast::<[usize; 2]>().read();
        let Ok(layout) = core::alloc::Layout::from_size_align(total, align) else {
            return;
        };
        alloc::alloc::dealloc(ptr.sub(align), layout);
    }
}

/// Kernel-heap `realloc` paired with `derp_aligned_alloc` / `derp_free`.
#[unsafe(no_mangle)]
pub extern "C" fn derp_realloc(ptr: *mut u8, new_size: usize) -> *mut u8 {
    if ptr.is_null() {
        return derp_aligned_alloc(16, new_size);
    }
    if new_size == 0 {
        derp_free(ptr);
        return core::ptr::null_mut();
    }
    // SAFETY: `ptr` was returned by `derp_aligned_alloc` / `derp_realloc`; `new_ptr` is disjoint.
    unsafe {
        let [old_total, align] = ptr.sub(16).cast::<[usize; 2]>().read();
        let old_size = old_total - align;
        let new_ptr = derp_aligned_alloc(align, new_size);
        if new_ptr.is_null() {
            return core::ptr::null_mut();
        }
        core::ptr::copy_nonoverlapping(ptr, new_ptr, old_size.min(new_size));
        derp_free(ptr);
        new_ptr
    }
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

struct WaitContext<'a, P, I> {
    park: &'a mut P,
    invoke: &'a mut I,
}

macro_rules! stack_callback {
    ($name:ident [$($params:tt)*] ($state:ident: $context:ty, $addr:ty $(, $arg:ident: $ty:ty)*) -> $ret:ty $body:block) => {
        unsafe extern "C" fn $name<$($params)*>(ctx: $addr, $($arg: $ty),*) -> $ret {
            // SAFETY: The caller lends a live stack context to one synchronous callback at a time.
            let $state = unsafe { &mut *(ctx as *mut $context) };
            $body
        }
    };
}

stack_callback!(park_trampoline[P: FnMut() -> u32, I](state: WaitContext<'_, P, I>, u64) -> u32 {
    (state.park)()
});

pub(crate) fn wait_park<P: FnMut() -> u32>(
    slot: usize, tid: u64, mode: u32, key: u64, seen: u64, try_only: bool, park: &mut P,
) -> u32 {
    let mut context = WaitContext { park, invoke: &mut () };
    let ctx = (&mut context as *mut WaitContext<'_, P, ()>) as u64;
    // SAFETY: `park_trampoline` and `ctx` remain valid for the synchronous `alum_wait_key` call.
    unsafe {
        scheduler_sync_ffi::alum_wait_key(
            slot, tid, mode, key, seen, try_only, ctx, Some(park_trampoline::<P, ()>),
        )
    }
}

pub(crate) fn alertable_wait<P, I>(slot: usize, owner: u64, park: &mut P, invoke: &mut I) -> u32
where
    P: FnMut() -> u32,
    I: FnMut(u64, u32, u64, u64) -> u32,
{
    stack_callback!(invoke_trampoline[P, I: FnMut(u64, u32, u64, u64) -> u32](
        state: WaitContext<'_, P, I>, u64, routine: u64, error: u32, bytes: u64, over: u64
    ) -> u32 {
        (state.invoke)(routine, error, bytes, over)
    });
    let mut ctx = WaitContext { park, invoke };
    let ctx_ptr = (&mut ctx as *mut WaitContext<'_, P, I>) as u64;
    // SAFETY: Both function pointers and `ctx_ptr` remain valid for the synchronous call.
    unsafe {
        scheduler_sync_ffi::alum_alertable_wait(
            slot, owner, ctx_ptr, Some(park_trampoline::<P, I>), Some(invoke_trampoline::<P, I>),
        )
    }
}

pub(crate) fn iocp_create(id: u64, wake: u64) -> u32 {
    win64_net_io_ffi::wnio_create(id, wake)
}

pub(crate) fn iocp_destroy(id: u64) -> u32 {
    win64_net_io_ffi::wnio_destroy(id)
}

#[allow(dead_code)]
pub(crate) fn iocp_post(id: u64, packet: IocpPacket) -> Result<u64, u32> {
    let mut wake = 0u64;
    let rc = win64_net_io_ffi::wnio_post(id, packet, &mut wake);
    if rc == 0 { Ok(wake) } else { Err(rc) }
}

pub(crate) fn iocp_dequeue(id: u64) -> Result<(IocpPacket, u64), u32> {
    let mut packet = IocpPacket::default();
    let mut wake = 0u64;
    let rc = win64_net_io_ffi::wnio_dequeue(id, &mut packet, &mut wake);
    if rc == 0 { Ok((packet, wake)) } else { Err(rc) }
}

#[allow(dead_code)]
pub(crate) fn wpipe_submit_io(req: WpipeRequest) -> Result<u64, u32> {
    let mut value = 0;
    let err = win64_pipes_ffi::wpipe_submit_io(req, &mut value);
    if err == 0 { Ok(value) } else { Err(err) }
}

#[allow(dead_code)]
pub(crate) fn wa_wave_open(i: usize, epoch: u64) -> u32 {
    win64_audio_ring_ffi::wa_wave_open(i, epoch)
}

#[inline]
pub(crate) fn dw_submit(id: u64, frame: BsFrame) -> bool {
    let BsDamage { left, top, right, bottom } = frame.damage;
    desktop_window_ffi::dw_submit(id, desktop_window_ffi::Frame {
        sequence: frame.sequence, due: frame.due, input_ns: frame.input_ns,
        left, top, right, bottom,
    })
}

#[inline]
pub(crate) fn dw_retry(id: u64, chain: usize, receipt: u64) -> Option<BsFrame> {
    let frame = desktop_window_ffi::dw_retry(id, chain, receipt);
    (frame.sequence != 0).then_some(BsFrame {
        sequence: frame.sequence, due: frame.due, input_ns: frame.input_ns,
        damage: BsDamage {
            left: frame.left, top: frame.top, right: frame.right, bottom: frame.bottom,
        },
    })
}

/// Desktop rendering runs on the browser owner, outside compositor state borrows.
pub(crate) mod eco {
    #[allow(dead_code, non_camel_case_types)]
    mod clock {
        include!(concat!(env!("OUT_DIR"), "/eco_core_ffi.rs"));
    }
    #[allow(dead_code, non_camel_case_types)]
    mod shell {
        include!(concat!(env!("OUT_DIR"), "/derp_ecosystem_ffi.rs"));
    }

    pub(crate) use shell::{
        EcoAction, EcoOutputInfo, EcoStatus, EcoWindowInfo,
        eco_shell_begin_windows as begin_windows, eco_shell_end_windows as end_windows,
        eco_shell_push_window as push_window, eco_shell_set_viewport as set_viewport,
        eco_shell_push_output as push_output, eco_shell_set_status as set_status,
        eco_shell_set_details as set_details, eco_shell_popup_size as popup_size,
        eco_shell_open_menu as open_menu,
        eco_shell_close_menu as close_menu, eco_shell_pointer as pointer,
        eco_shell_key as key, eco_shell_focus as focus,
    };
    pub use shell::EcoRegion;

    pub(crate) fn period_ns(refresh_millihz: u32) -> u64 {
        let mut clock = clock::FrameClock::default();
        clock::eco_frame_clock_init(refresh_millihz as i32, &mut clock);
        clock::eco_frame_clock_period_ns(clock)
    }

    pub(crate) enum ShellBytes<'a> {
        Init(&'static [u8]),
        Font(u32, &'static [u8]),
        Wallpaper(&'a [u8]),
        AppIcon(u32, &'a [u8]),
        Wifi(u32, u64, Option<&'a [u8]>),
        Clipboard(u32, u64, Option<&'a [u8]>),
    }

    pub(crate) fn supply(input: ShellBytes<'_>) -> bool {
        use ShellBytes::*;
        crate::browser_owner::shell_owner().assert_owner();
        let span = |data: Option<&[u8]>| data.map_or((core::ptr::null(), 0), |b| (b.as_ptr(), b.len()));
        // SAFETY: retained fonts are static. Images and entries are decoded or
        // copied during the call. A null span at index zero clears the list.
        unsafe {
            match input {
                Init(font) => shell::eco_shell_init(font.as_ptr(), font.len()),
                Font(slot, font) => shell::eco_shell_set_font(slot, font.as_ptr(), font.len()),
                Wallpaper(data) => shell::eco_shell_set_wallpaper(data.as_ptr(), data.len()),
                AppIcon(id, data) => shell::eco_shell_set_app_icon(id, data.as_ptr(), data.len()),
                Wifi(index, generation, data) => {
                    let (ptr, len) = span(data);
                    shell::eco_shell_set_wifi_entry(index, generation, ptr, len)
                }
                Clipboard(index, id, data) => {
                    let (ptr, len) = span(data);
                    shell::eco_shell_set_clipboard_entry(index, id, ptr, len)
                }
            }
        }
    }

    pub(crate) enum Surface {
        Panel { viewport_revision: u64 },
        Decoration { view: u64, id: u64, configure: u64 },
        Popup { view: u64, width: u32, height: u32 },
    }

    pub(crate) fn publish(surface: Surface) -> bool {
        use crate::browser_owner::{
            aluminos_compositor_v1_pixels, aluminos_shell_frame_v1_capture,
            aluminos_shell_frame_v1_release, shell_owner,
        };
        use crate::shell_native::aluminos_shell_regions_v1;
        shell_owner().assert_owner();
        // SAFETY: only this owner renders. Both spans stay live until the next
        // render on this surface. Region submission and BGRA publication copy
        // synchronously and neither reenters DerpL. Release our one capture.
        unsafe {
            let (view, pixels, regions) = match surface {
                Surface::Panel { viewport_revision } => {
                    if !shell::eco_shell_render_panel() { return false; }
                    (2, shell::eco_shell_panel_pixels(), Some((viewport_revision, shell::eco_shell_panel_regions())))
                }
                Surface::Decoration { view, id, configure } => {
                    if !shell::eco_shell_render_decoration(view, id) { return false; }
                    (view, shell::eco_shell_decor_pixels(), Some((configure, shell::eco_shell_decor_regions())))
                }
                Surface::Popup { view, width, height } => {
                    if !shell::eco_shell_render_popup(width, height) { return false; }
                    (view, shell::eco_shell_popup_pixels(), None)
                }
            };
            if let Some((revision, regions)) = regions
                && aluminos_shell_regions_v1(view, revision, regions.ptr, regions.count) == 0
            {
                return false;
            }
            let capture = aluminos_shell_frame_v1_capture(view, pixels.width, pixels.height);
            // Capture identities increase even across input-only repaints.
            aluminos_compositor_v1_pixels(capture, capture, pixels.ptr, pixels.width, pixels.height, pixels.stride as usize);
            aluminos_shell_frame_v1_release(capture);
        }
        true
    }
}

#[allow(dead_code)]
pub(crate) mod pci_bus {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/pci_bus_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        PciReply, PciIo, PciSizedBar, PciBars, PciBarSpec, PciWindow, PciAperture,
        PciActiveTranslation, PciResetClearPlan, PciMsixLayout, PciBarLengths, PciMsiLayout,
        PciClaimResult, PciSpan, PciExclusions, PciBorrow, PciIrqResult, PciIrqContext, PciSummary,
        PciLimits, PciRoot, PciCapability, PciFunction, PciScan, PciChoice, PciCandidate,
        PciInventory, pci_bus_bounds as bounds, pci_bus_subregion as subregion,
        pci_bus_describe as describe,
        pci_bus_master_interrupts_contained as master_interrupts_contained,
        pci_bus_bar_window as bar_window, pci_bus_bar_access as bar_access,
        pci_bus_release_bar as release_bar, pci_bus_poisoned as poisoned,
        pci_bus_runtime_transfer as runtime_transfer, pci_bus_address as address,
        pci_bus_bus_window as bus_window, pci_bus_valid_root as valid_root,
        pci_bus_directly_connects as directly_connects, pci_bus_modern_virtio as modern_virtio,
        pci_bus_bar_bytes as bar_bytes, pci_bus_retained_address as retained_address,
        pci_bus_default_limits as default_limits, pci_bus_bridge_register as bridge_register,
    };

    macro_rules! with_callbacks {
        ($call:ident($($arg:expr),* $(,)?)) => {
            // SAFETY: Each descriptor borrows its context exclusively until the
            // synchronous call returns. No callback or context is retained.
            unsafe { ffi::$call($($arg),*) }
        };
    }

    // Width zero reads the clock. Bit 3 marks writes.
    unsafe extern "C" fn access<F: FnMut(u32, u32, u32) -> PciReply>(
        ctx: u64, offset: u32, width: u32, value: u32,
    ) -> PciReply {
        // SAFETY: the calling wrapper holds F exclusively throughout the transaction.
        let callback = unsafe { &mut *(ctx as *mut F) };
        callback(offset, width, value)
    }

    macro_rules! io_calls {
        ($($name:ident($([$owner:ident],)? io $(, $arg:ident: $ty:ty)*) -> $ret:ty = $call:ident;)+) => {
            $(
                pub(crate) fn $name<F: FnMut(u32, u32, u32) -> PciReply>(
                    $($owner: u32,)? io: &mut F, $($arg: $ty),*
                ) -> $ret {
                    let io = PciIo { ctx: core::ptr::from_mut(io) as u64, access: Some(access::<F>) };
                    with_callbacks!($call($($owner,)? io, $($arg),*))
                }
            )+
        };
    }

    io_calls! {
        clear_bus_master(io) -> u32 = pci_bus_clear_bus_master;
        size_bars(io) -> PciBars = pci_bus_size_bars;
        size_memory_bars(io) -> PciBars = pci_bus_size_memory_bars;
        restore_reset_bars(io, spec: PciBarSpec) -> u32 = pci_bus_restore_reset_bars;
        assign_unassigned_bar0(io, bus: u64, bytes: u64) -> u32 = pci_bus_assign_unassigned_bar0;
        bridge_covers(io, bar: PciSizedBar, prefetch: bool) -> u32 = pci_bus_bridge_covers;
        active_translation(io) -> PciActiveTranslation = pci_bus_active_translation;
        translation_off(io) -> u32 = pci_bus_translation_off;
        find_pcie_ext_cap(io, id: u16) -> u32 = pci_bus_find_pcie_ext_cap;
        admit_bus_master(io) -> u32 = pci_bus_admit_bus_master;
        clear_reset_interrupts(io, apply: bool) -> PciResetClearPlan = pci_bus_clear_reset_interrupts;
        prepare_msix(io, bars: PciBarLengths) -> PciMsixLayout = pci_bus_prepare_msix;
        activate_msix(io, layout: PciMsixLayout) -> u32 = pci_bus_activate_msix;
        prepare_msi(io) -> PciMsiLayout = pci_bus_prepare_msi;
        activate_msi(io, layout: PciMsiLayout, address: u64, data: u32) -> u32 = pci_bus_activate_msi;
        disable_msi(io, layout: PciMsiLayout) -> u32 = pci_bus_disable_msi;
        quarantine_decode([owner], io, cmd: u32) -> u32 = pci_bus_quarantine_decode;
        enable([owner], io, master: bool, domain_matches: bool) -> u32 = pci_bus_enable;
        prepare_route(io, context: PciIrqContext, msix: bool) -> PciIrqResult = pci_bus_prepare_route;
        activate_route(io, context: PciIrqContext, tag: u64, address: u64, data: u32) -> u32 = pci_bus_activate_route;
        release_msi(io, context: PciIrqContext, tag: u64, cancel: bool) -> u32 = pci_bus_release_msi;
        reset_xhci(io, vendor: u16) -> u32 = pci_bus_reset_xhci;
        reset_nvme(io) -> u32 = pci_bus_reset_nvme;
        reset_hda(io) -> u32 = pci_bus_reset_hda;
        reset_lpss_i2c(io) -> u32 = pci_bus_reset_lpss_i2c;
        suspend_pm_d3hot(io) -> PciReply = pci_bus_suspend_pm_d3hot;
        wake_pm_d0(io) -> u32 = pci_bus_wake_pm_d0;
        idle_pcie_function(io) -> u32 = pci_bus_idle_pcie_function;
        function_reset(io) -> u32 = pci_bus_function_reset;
        config_read([owner], io, offset: u64, width: u64) -> PciReply = pci_bus_config_read;
        suspend([owner], io) -> PciReply = pci_bus_suspend;
    }

    macro_rules! callback {
        ($name:ident($state:ident: $context:ty, $($arg:ident: $ty:ty),+) -> $ret:ty $body:block) => {
            unsafe extern "C" fn $name(ctx: u64, $($arg: $ty),+) -> $ret {
                // SAFETY: the wrapper lends its context exclusively to one callback at a time.
                let $state = unsafe { &mut *(ctx as *mut $context) };
                $body
            }
        };
    }

    struct Aperture<'a> {
        windows: &'a [PciWindow],
        bases: &'a [u64],
        conflicts: &'a mut dyn FnMut(u64, u64) -> bool,
    }

    impl Aperture<'_> {
        fn raw(&mut self) -> PciAperture {
            callback!(window(a: Aperture<'_>, index: u32) -> PciWindow { a.windows[index as usize] });
            callback!(occupied(a: Aperture<'_>, index: u32) -> u64 { a.bases[index as usize] });
            callback!(conflicts(a: Aperture<'_>, base: u64, bytes: u64) -> bool {
                (a.conflicts)(base, bytes)
            });
            PciAperture {
                windows: self.windows.len().try_into().expect("PCI window count"),
                bases: self.bases.len().try_into().expect("PCI base count"),
                ctx: core::ptr::from_mut(self) as u64,
                window: Some(window),
                occupied: Some(occupied),
                conflicts: Some(conflicts),
            }
        }
    }

    pub(crate) fn translate(bar: PciSizedBar, windows: &[PciWindow]) -> PciReply {
        let mut a = Aperture { windows, bases: &[], conflicts: &mut |_, _| false };
        with_callbacks!(pci_bus_translate(bar, a.raw()))
    }

    pub(crate) fn select_unassigned_mmio_bar(
        windows: &[PciWindow], bases: &[u64], bytes: u64, mut conflicts: impl FnMut(u64, u64) -> bool,
    ) -> Option<u64> {
        let mut a = Aperture { windows, bases, conflicts: &mut conflicts };
        let address = with_callbacks!(pci_bus_select_unassigned_mmio_bar(a.raw(), bytes));
        (address != 0).then_some(address)
    }

    fn exclusions(spans: &mut &[PciSpan]) -> PciExclusions {
        callback!(get(spans: &[PciSpan], index: u32) -> PciSpan { spans[index as usize] });
        PciExclusions {
            count: spans.len().try_into().expect("PCI exclusion count"),
            ctx: core::ptr::from_mut(spans) as u64,
            get: Some(get),
        }
    }

    pub(crate) fn claim(bdf: u32, ecam: u64, mut spans: &[PciSpan]) -> PciClaimResult {
        with_callbacks!(pci_bus_claim(bdf, ecam, exclusions(&mut spans)))
    }

    pub(crate) fn reserve_bar(
        owner: u32, index: u32, start: u64, bytes: u64, prefetch: bool, mut spans: &[PciSpan],
    ) -> PciClaimResult {
        with_callbacks!(pci_bus_reserve_bar(owner, index, start, bytes, prefetch, exclusions(&mut spans)))
    }

    pub(crate) fn enumerate(
        roots: &[PciRoot], limits: PciLimits,
        read: &mut dyn FnMut(u32, u32, u32) -> PciReply,
        visit: &mut dyn FnMut(&PciFunction) -> PciReply,
    ) -> PciSummary {
        struct Scan<'a> {
            roots: &'a [PciRoot],
            read: &'a mut dyn FnMut(u32, u32, u32) -> PciReply,
            visit: &'a mut dyn FnMut(&PciFunction) -> PciReply,
        }
        callback!(root(scan: Scan<'_>, index: u64) -> PciRoot { scan.roots[index as usize] });
        callback!(fetch(scan: Scan<'_>, bdf: u32, offset: u32, width: u32) -> PciReply {
            (scan.read)(bdf, offset, width)
        });
        callback!(accept(scan: Scan<'_>, function: *const PciFunction) -> PciReply {
            // SAFETY: the enumerator supplies a live descriptor for this visit.
            (scan.visit)(unsafe { &*function })
        });
        let mut scan = Scan { roots, read, visit };
        let request = PciScan {
            ctx: core::ptr::from_mut(&mut scan) as u64,
            roots: roots.len() as u64,
            limits,
            root: Some(root),
            read: Some(fetch),
            visit: Some(accept),
        };
        with_callbacks!(pci_bus_enumerate(request))
    }

    pub(crate) struct Inventory<'a> {
        pub candidates: &'a [PciCandidate],
        pub belongs: bool,
        pub segment: u16,
        pub base_bus: u8,
    }

    pub(crate) fn select_device(
        mut inventory: Inventory<'_>, kind: u32, index: u64, parent: Option<u64>, gpu_bdf: u32,
    ) -> PciChoice {
        callback!(get(inventory: Inventory<'_>, index: u64) -> PciCandidate {
            inventory.candidates[index as usize]
        });
        let inv = PciInventory {
            count: inventory.candidates.len() as u64,
            belongs: inventory.belongs,
            segment: inventory.segment,
            base_bus: inventory.base_bus,
            ctx: core::ptr::from_mut(&mut inventory) as u64,
            get: Some(get),
        };
        with_callbacks!(pci_bus_select_device(inv, kind, index, parent.unwrap_or(u64::MAX), gpu_bdf))
    }
}

#[allow(dead_code)]
pub(crate) mod input_router {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/input_router_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        WindowSwitch, RouterSeatSnapshot, RouterCommand, RouterCommandBatch, RouterBounds,
        RouterDesktop, RouterEvent, RouterNavigation, RouterContext, RouterRing,
        RouterSwitchAction, RouterRange, RouterBatches, RouterAdmission, RouterKeyInfo,
        RouterDeliveryResult, RouterSize, RouterOverlay, RouterStep, SURFACE_POINTER,
        SURFACE_FOCUS, SURFACE_KEY, VIEW_RESIZE, VIEW_FOCUS, VIEW_POINTER, VIEW_KEY, FOCUS, RESIZE,
        POINTER, KEY, WHEEL, KEY_EVENT, BUTTON, ABSOLUTE, RELATIVE, SCROLL, PRECISE, PEN, RESYNC,
        PRESS, RELEASE, REPEAT, US, ESCAPE, BACKSPACE, TAB, ENTER, LEFT_SHIFT, RIGHT_SHIFT,
        LEFT_CONTROL, RIGHT_CONTROL, LEFT_ALT, RIGHT_ALT, LEFT_META, RIGHT_META, CAPS_LOCK,
        NUM_LOCK, SCROLL_LOCK, UP, DOWN, LEFT, RIGHT, HOME, END, PAGE_UP, PAGE_DOWN, INSERT,
        DELETE, FUNCTION, MEDIA, POWER, SLEEP, WAKE, COMPLETED, REJECTED, BUSY, ERROR, DISMISS,
        CANCEL_GESTURE, SNAP, NAV_CONSUMED, WORKSPACE, DIRECTION, GROUP_TAB, HISTORY, LAUNCHER,
        SHOW_DESKTOP, RAISE, RESTORE, RESTORE_EXTERNAL, ir_snapshot as snapshot,
        ir_enable_shell as enable_shell, ir_modifiers as modifiers, ir_lock_leds as lock_leds,
        ir_release_pointer as release_pointer, ir_output_changed as output_changed,
        ir_suspend_output as suspend_output, ir_replace_output_commands as replace_output_commands,
        ir_retain_surfaces as retain_surfaces, ir_after_event as after_event,
        ir_consume as consume, ir_resynchronize as resynchronize,
        ir_navigation_complete as navigation_complete, ir_switch_outcome as switch_outcome,
        ir_focus_view as focus_view, ir_focus_surface as focus_surface,
        ir_composition_focus as composition_focus, ir_reconcile_popup as reconcile_popup,
        ir_surface_target as surface_target, ir_before_event as before_event,
        ir_navigation_bit as navigation_bit, ir_navigation as navigation,
        ir_candidate as candidate, ir_switch_event as switch_event,
        ir_switch_complete as switch_complete, ir_scan as scan, ir_batch as batch,
        ir_device_boundary as device_boundary, ir_admission as admission,
        ir_registered_boundary as registered_boundary, ir_motion as motion,
        ir_shell_redraw as shell_redraw, ir_browser_modifiers as browser_modifiers,
        ir_system_key as system_key, ir_browser_key as browser_key,
        ir_view_key_event as view_key_event, ir_requests_shutdown as requests_shutdown,
        ir_requests_usb_diagnostic as requests_usb_diagnostic,
        ir_requests_usb_watch as requests_usb_watch,
        ir_requests_usb_reconnect as requests_usb_reconnect,
        ir_requests_usb_write_watch as requests_usb_write_watch,
        ir_requests_usb_timeout_probe as requests_usb_timeout_probe, ir_disposition as disposition,
        ir_view_disposition as view_disposition,
        ir_pointer_matches_configure as pointer_matches_configure,
        ir_can_coalesce_move as can_coalesce_move, ir_retain_command as retain_command,
        ir_reserve as reserve, ir_retry_delay_ms as retry_delay_ms, ir_observe as observe,
        ir_retire as retire, ir_command_matches_configure as command_matches_configure,
        ir_view_content_size_with_title as view_content_size_with_title,
        ir_view_content_size as view_content_size, ir_preedit_font_size as preedit_font_size,
        ir_native_command as native_command, ir_key_fallback as key_fallback,
        ir_overlay as overlay, ir_drain_next as drain_next, ir_batch_step as batch_step,
        ir_batch_advance as batch_advance, ir_pointer as pointer, ir_key as key,
        ir_seat_new as seat_new,
    };
}

#[allow(dead_code)]
pub(crate) mod win64_security {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/win64_security_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        WsecBytes, WsecResult, WsecOutput, WsecChange, WsecParts, WsecMapping, WsecObject,
        WSEC_FILE, WSEC_NAMED, WSEC_PROCESS, WSEC_THREAD, WSEC_TOKEN, WSEC_HANDLE, WSEC_SYNC,
        wsec_validate_fields as validate_fields, wsec_session as session, wsec_reset as reset,
        wsec_shutdown as shutdown, wsec_is_token as is_token, wsec_object_id as object_id,
        wsec_valid as valid, wsec_close as close, wsec_retire as retire,
        wsec_open_process_token as open_process_token, wsec_open_thread_token as open_thread_token,
        wsec_set_thread_token as set_thread_token, wsec_duplicate as duplicate,
        wsec_duplicate_token as duplicate_token, wsec_primary as primary,
        wsec_install_primary as install_primary,
    };

    use alloc::vec::Vec;

    fn bytes(data: &[u8]) -> WsecBytes {
        WsecBytes { ptr: data.as_ptr(), len: data.len() }
    }

    fn part(data: Option<&[u8]>) -> WsecBytes {
        data.map_or(WsecBytes { ptr: core::ptr::null(), len: 0 }, bytes)
    }

    fn output(data: &mut [u8]) -> WsecOutput {
        WsecOutput { ptr: data.as_mut_ptr(), len: data.len() }
    }

    #[derive(Clone, Copy, Default)]
    pub(crate) struct Parts<'a> {
        pub owner: Option<&'a [u8]>,
        pub group: Option<&'a [u8]>,
        pub sacl: Option<&'a [u8]>,
        pub dacl: Option<&'a [u8]>,
    }

    impl Parts<'_> {
        fn raw(self) -> WsecParts {
            WsecParts {
                owner: part(self.owner),
                group: part(self.group),
                sacl: part(self.sacl),
                dacl: part(self.dacl),
            }
        }
    }

    #[derive(Clone, Copy, Default)]
    pub(crate) struct Object<'a> {
        pub kind: u32,
        pub directory: bool,
        pub id: u64,
        pub name: &'a [u8],
    }

    impl Object<'_> {
        fn raw(self) -> WsecObject {
            WsecObject {
                kind: self.kind,
                directory: self.directory.into(),
                id: self.id,
                name: bytes(self.name),
            }
        }
    }

    #[derive(Clone, Copy, Default)]
    pub(crate) struct Change<'a> {
        pub mask: u32,
        pub mode: u32,
        pub flags: u32,
        pub multiple: u64,
        pub operation: u32,
        pub form: u32,
        pub principal: &'a [u8],
    }

    macro_rules! security_calls {
        ($($name:ident($($arg:ident: $ty:ty $(=> $convert:path)?),*) -> $ret:ty = $call:ident;)+) => {
            $(
                pub(crate) fn $name($($arg: $ty),*) -> $ret {
                    $($(let $arg = $convert($arg);)?)*
                    // SAFETY: All spans borrow live inputs or exclusive outputs for this call.
                    unsafe { ffi::$call($($arg),*) }
                }
            )+
        };
    }

    security_calls! {
        valid_sid(input: &[u8] => bytes) -> bool = wsec_valid_sid;
        equal_sid(left: &[u8] => bytes, right: &[u8] => bytes) -> WsecResult = wsec_equal_sid;
        parse_sid(text: &[u8] => bytes, out: &mut [u8] => output) -> WsecResult = wsec_parse_sid;
        numeric_sid(input: &[u8] => bytes, out: &mut [u8] => output) -> WsecResult = wsec_numeric_sid;
        well_known(kind: u32, out: &mut [u8] => output) -> WsecResult = wsec_well_known;
        logon_sid(luid: u64, out: &mut [u8] => output) -> WsecResult = wsec_logon_sid;
        session_sid(out: &mut [u8] => output) -> WsecResult = wsec_session_sid;
        integrity_sid(rid: u32, out: &mut [u8] => output) -> WsecResult = wsec_integrity_sid;
        integrity_rid(input: &[u8] => bytes) -> WsecResult = wsec_integrity_rid;
        ace(kind: u32, flags: u32, mask: u32, principal: &[u8] => bytes, out: &mut [u8] => output) -> WsecResult
            = wsec_ace;
        entries(acl: &[u8] => bytes) -> WsecResult = wsec_entries;
        insert_aces(acl: &mut [u8] => output, revision: u32, index: u32, extra: &[u8] => bytes) -> WsecResult
            = wsec_insert_aces;
        inherit_dacl(parent: &[u8] => bytes, directory: bool, out: &mut [u8] => output) -> WsecResult
            = wsec_inherit_dacl;
        relative_descriptor(parts: Parts<'_> => Parts::raw, control: u8, out: &mut [u8] => output) -> WsecResult
            = wsec_relative_descriptor;
        parse_descriptor(text: &[u8] => bytes, revision: u32, out: &mut [u8] => output) -> WsecResult
            = wsec_parse_descriptor;
        query_information(pid: u32, h: u64, class: u32, base: u64, out: &mut [u8] => output) -> WsecResult
            = wsec_query_information;
        set_information(pid: u32, h: u64, class: u32, len: u32, data: &[u8] => bytes) -> u32 = wsec_set_information;
        check_membership(pid: u32, h: u64, principal: &[u8] => bytes) -> WsecResult = wsec_check_membership;
        allowed(pid: u32, acl: &[u8] => bytes, generic: WsecMapping) -> WsecResult = wsec_allowed;
        check_dacl(pid: u32, h: u64, acl: &[u8] => bytes, desired: u32, generic: WsecMapping) -> WsecResult
            = wsec_check_dacl;
        access_check(
            pid: u32, h: u64, dacl: Option<&[u8]> => part, sacl: Option<&[u8]> => part, desired: u32,
            generic: WsecMapping
        ) -> WsecResult = wsec_access_check;
        access_descriptor(
            pid: u32, h: u64, descriptor: &[u8] => bytes, desired: u32, generic: WsecMapping,
            privileges: &mut [u8] => output
        ) -> WsecResult = wsec_access_descriptor;
        file_key(raw: &[u8] => bytes, cwd: &[u8] => bytes, out: &mut [u8] => output) -> WsecResult = wsec_file_key;
        get_security(key: Object<'_> => Object::raw, ty: u32, fields: u32, out: &mut [u8] => output) -> WsecResult
            = wsec_get_security;
        set_security(
            pid: u32, key: Object<'_> => Object::raw, ty: u32, fields: u32, parts: Parts<'_> => Parts::raw
        ) -> u32 = wsec_set_security;
    }

    pub(crate) fn merge_acl(
        prior: Option<&[u8]>, changes: &[Change<'_>], out: &mut [u8],
    ) -> WsecResult {
        let mut list = Vec::new();
        if list.try_reserve_exact(changes.len()).is_err() {
            return WsecResult { value: 0, error: 8 };
        }
        list.extend(changes.iter().map(|c| WsecChange {
            mask: c.mask,
            mode: c.mode,
            flags: c.flags,
            multiple: c.multiple,
            operation: c.operation,
            form: c.form,
            principal: bytes(c.principal),
        }));
        // SAFETY: the list and each borrowed SID stay live until the merge returns.
        unsafe { ffi::wsec_merge_acl(part(prior), list.as_ptr(), list.len(), output(out)) }
    }

    pub(crate) fn restrict(
        pid: u32, h: u64, flags: u32, disable: &[&[u8]], delete_count: u32,
        delete_ptr: u64, limits: &[&[u8]],
    ) -> WsecResult {
        let mut list = Vec::new();
        if list.try_reserve_exact(disable.len() + limits.len()).is_err() {
            return WsecResult { value: 0, error: 8 };
        }
        list.extend(disable.iter().chain(limits).map(|sid| bytes(sid)));
        let (disabled, restricted) = list.split_at(disable.len());
        // SAFETY: both lists borrow live SIDs. The guest delete address is only checked for zero.
        unsafe {
            ffi::wsec_restrict(
                pid, h, flags, disabled.as_ptr(), disabled.len(), delete_count, delete_ptr,
                restricted.as_ptr(), restricted.len(),
            )
        }
    }

    /// Collect a length-returning operation with Win32 buffer sizing.
    pub(crate) fn collect_bytes(mut write: impl FnMut(&mut [u8]) -> WsecResult) -> Result<Vec<u8>, u32> {
        let mut buf = Vec::new();
        let mut result = write(&mut buf);
        if result.error == 122 {
            let size = usize::try_from(result.value).map_err(|_| 8u32)?;
            buf.try_reserve_exact(size).map_err(|_| 8u32)?;
            buf.resize(size, 0);
            result = write(&mut buf);
        }
        if result.error != 0 {
            return Err(result.error);
        }
        if result.value > buf.len() as u64 {
            return Err(87);
        }
        buf.truncate(result.value as usize);
        Ok(buf)
    }
}

#[allow(dead_code)]
pub(crate) mod linux_tmpfs {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/linux_tmpfs_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        TmpfsPath, TmpfsOpenResult, TmpfsTime, TmpfsBytes, TmpfsMutResult, TmpfsStat,
        TmpfsDirEntry, ltmpfs_shutdown as shutdown, ltmpfs_reset as reset,
        ltmpfs_close_handle as close_handle, ltmpfs_fstat as fstat,
        ltmpfs_content_gen as content_gen, ltmpfs_total_bytes as total_bytes,
        ltmpfs_set_size as set_size, ltmpfs_fchmod as fchmod, ltmpfs_fchown as fchown,
        ltmpfs_futimens as futimens,
    };

    fn path_bytes(path: &[u8]) -> TmpfsPath {
        TmpfsPath { data: path.as_ptr(), len: path.len() }
    }

    pub(crate) fn strip_tmpfs_prefix(path: &str) -> Result<&str, i64> {
        let (mut start, mut len) = (0, 0);
        // SAFETY: the path stays live and both range outputs are exclusive.
        let error = unsafe {
            ffi::ltmpfs_strip_tmpfs_prefix(path_bytes(path.as_bytes()), &mut start, &mut len)
        };
        if error != 0 {
            return Err(error);
        }
        path.get(start..).and_then(|tail| tail.get(..len)).ok_or(-22)
    }

    /// Length is the required capacity when the buffer is too small.
    pub(crate) struct Reply<T> {
        pub result: T,
        pub len: usize,
        pub external: bool,
    }

    macro_rules! path_calls {
        ($($name:ident([$($path:ident),*] $(, $arg:ident: $ty:ty)*) -> $ret:ty = $call:ident;)+) => {
            $(
                pub(crate) fn $name(
                    $($path: impl AsRef<[u8]>,)* $($arg: $ty,)* buffer: &mut [u8],
                ) -> Reply<$ret> {
                    let mut bytes = TmpfsBytes {
                        data: buffer.as_mut_ptr(), capacity: buffer.len(), len: 0, external: false,
                    };
                    // SAFETY: paths stay live and the output capacity matches the exclusive slice.
                    let result = unsafe {
                        ffi::$call($(path_bytes($path.as_ref()),)* $($arg,)* &mut bytes)
                    };
                    Reply { result, len: bytes.len, external: bytes.external }
                }
            )+
        };
    }

    path_calls! {
        open([path], flags: u32, mode: u32, uid: u32, gid: u32, now: TmpfsTime) -> TmpfsOpenResult = ltmpfs_open;
        stat([path], follow: bool, out: &mut TmpfsStat) -> i64 = ltmpfs_stat;
        lookup([path], follow: bool, ino: &mut u64) -> i64 = ltmpfs_lookup;
        access([path]) -> i64 = ltmpfs_access;
        mkdir([path], mode: u32, uid: u32, gid: u32, now: TmpfsTime) -> TmpfsMutResult = ltmpfs_mkdir;
        rmdir([path], now: TmpfsTime) -> TmpfsMutResult = ltmpfs_rmdir;
        unlink([path], now: TmpfsTime) -> TmpfsMutResult = ltmpfs_unlink;
        link([src, dst], now: TmpfsTime) -> TmpfsMutResult = ltmpfs_link;
        symlink([target, path], uid: u32, gid: u32, now: TmpfsTime) -> TmpfsMutResult = ltmpfs_symlink;
        readlink([path]) -> i64 = ltmpfs_readlink;
        rename([src, dst], flags: u32, now: TmpfsTime) -> TmpfsMutResult = ltmpfs_rename;
        readdir([], ino: u64, cursor: usize, out: &mut TmpfsDirEntry) -> i64 = ltmpfs_readdir;
        chmod([path], mode: u32, now: TmpfsTime) -> i64 = ltmpfs_chmod;
        chown([path], follow: bool, uid: u32, gid: u32, now: TmpfsTime) -> i64 = ltmpfs_chown;
        utimens([path], follow: bool, atime: TmpfsTime, mtime: TmpfsTime, now: TmpfsTime) -> i64 = ltmpfs_utimens;
    }
}

#[allow(dead_code)]
pub(crate) mod boot_tables {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/boot_tables_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        BtSpan, BtImage, BtMapping, BtReply, BtRegion, BtManifestRegion, BtStats, BtExtent,
        BtRecord, BtLookup, BtWindow, BtWrite,
        bt_physical_range as physical_range, bt_hhdm_ram_mapping as hhdm_ram_mapping,
        bt_prepare as prepare, bt_take as take, bt_handoff as handoff,
        bt_retain_manifest as retain_manifest, bt_stats as stats,
        bt_worst_case_tables as worst_case_tables,
        bt_worst_case_tables_for_mapping as worst_case_tables_for_mapping,
        bt_low_watermark as low_watermark, bt_chunk_pages as chunk_pages,
        bt_buffer_capacity as buffer_capacity, bt_swap_buffer as swap_buffer,
        bt_valid_extent as valid_extent, bt_attach_extent as attach_extent,
        bt_allocate_table_id as allocate_table_id, bt_adopt_prefix as adopt_prefix,
        bt_lookup as lookup, bt_extension_allowed as extension_allowed,
        bt_extension_allowed_bounded as extension_allowed_bounded,
        bt_retained_extension as retained_extension,
        bt_owned_remap_allowed_bounded as owned_remap_allowed_bounded,
        bt_publication_offset as publication_offset, bt_publish_bounded as publish_bounded,
        bt_change_bounded as change_bounded, bt_change_value as change_value,
    };

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants! { usize,
        TABLE_PAGES = 4096, TRANSITION_PAGES = 8, MAP_CAPACITY = 8192, EXTENSION_WRITES = 64,
        OWNED_WRITES = 520, LOW_WATERMARK = 64,
    }
    constants! { u32,
        OK = 0, TAKEN = 1, IMAGE_RANGE = 2, STORAGE = 3, CAPACITY = 4, ALLOCATION = 5, MISMATCH = 6,
        DESCRIPTOR = 7, GEOMETRY = 8, BOUND = 9, COVERAGE = 10, DEVICE_ALIAS = 11, WC_ALIAS = 12,
        DMA_BOOT_ONLY = 13, FRAMEBUFFER = 14, KIND = 15, EXCLUDED = 16, OVERLAP = 17, SHARED = 18,
        SYMBOLS = 19, WINDOW = 20, CACHE_ALIAS = 21, WRITE_ALIAS = 22, EXEC_ALIAS = 23,
        NORMAL = 0, DEVICE = 1, DEVICE_WC = 2, DMA_WC = 3, BOOT_FB = 4,
        RO = 0, RW = 1, RX = 2,
        USABLE = 0, BOOTLOADER = 1, IMAGE = 2, FIRMWARE = 3, FIRMWARE_SHARED = 4, RESERVED = 5,
    }

    pub(crate) fn recoverable(message: &str) -> bool {
        ffi::bt_recoverable(message.as_bytes())
    }

    #[test]
    fn copy_directory_respects_capacity() {
        let src = [BtRecord { transition: true, ..Default::default() }; 2];
        let mut dst = [BtRecord::default(); 2];
        assert!(!swap_buffer(&src, &mut dst[..1]));
        assert_eq!(dst, [BtRecord::default(); 2]);
        assert!(swap_buffer(&src, &mut dst));
        assert_eq!(dst, src);
        assert_eq!(low_watermark(), LOW_WATERMARK);
        assert!(recoverable("table chunk frame allocation"));
    }
}

#[allow(dead_code)]
pub(crate) mod kernel_heap {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/kernel_heap_ffi.rs"));
    }
    #[allow(unused)]
    pub(crate) use ffi::*;

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants! { usize,
        PAGE = 4096, ARENA = 8388608, SLABS = 9437184, LIMIT = 4294967296, UNIT = 16, CLASS = 16384,
        HOMES = 64, NONE = 64, READY = 2, CACHE = 9216, BOOT = 11264, FIXED = 35845,
        PERMANENT = 0, DEMAND = 1, RETIRED = 2, FREE = 0, LIVE = 1, CACHED = 2,
    }
    constants! { u32,
        OK = 0, TAKEN = 1, IMAGE = 2, NOT_READY = 3, INVALID = 4, OVERLAP = 5, CAPACITY = 6, METADATA = 7,
    }

    #[test]
    fn arena_round_trip() {
        let mut s = KhState::default();
        let mut words = [0; FIXED];
        let image = KhImage { start: PAGE, arena: PAGE, slabs: PAGE + ARENA,
            bytes: ARENA + SLABS, low: PAGE, high: PAGE + ARENA + SLABS };
        assert_eq!(kh_init(&mut s, &mut words, image), OK);
        let layout = KhLayout { bytes: PAGE, alignment: PAGE, cpu: NONE };
        let p = kh_alloc(&mut s, &mut words, layout);
        assert_eq!(p, image.arena);
        assert!(kh_dealloc(&mut s, &mut words, p, layout));
        assert!(kh_close(&mut s));
    }
}

#[allow(dead_code)]
pub(crate) mod audio_mixer {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/audio_mixer_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        AmVolume, AmBusStats, AmClock, AmWriteResult, AmFrame, AmPcm, AmStageResult,
        am_volume as volume, am_volume_reset as volume_reset,
        am_volume_set_level as volume_set_level, am_volume_set_muted as volume_set_muted,
        am_volume_adjust as volume_adjust, am_volume_percent as volume_percent,
        am_volume_generation as volume_generation, am_worker_home as worker_home,
        am_configure as configure, am_bus_stats as bus_stats, am_open_channel as open_channel,
        am_begin as begin, am_clock as clock, am_set_channel_level as set_channel_level,
        am_set_channel_gain as set_channel_gain, am_set_channel_mute as set_channel_mute,
        am_playing as playing, am_writable_frames as writable_frames, am_end as end,
        am_close_channel as close_channel, am_output_frame as output_frame,
        am_commit_period as commit_period, am_complete_period as complete_period,
        am_discard_period as discard_period,
    };

    pub(crate) const OK: u32 = 0;
    pub(crate) const BUSY: u32 = 1;
    pub(crate) const DEVICE: u32 = 2;
    pub(crate) const INVALID: u32 = 3;
    pub(crate) const EMPTY: u32 = 4;

    pub(crate) const LOUDER: u8 = 0;
    pub(crate) const QUIETER: u8 = 1;
    pub(crate) const TOGGLE_MUTE: u8 = 2;

    const SILENCE: AmPcm = AmPcm { frames: [AmFrame { left: 0, right: 0 }; 1024] };

    fn copy_input(pcm: &mut AmPcm, frames: &[[i16; 2]]) {
        for (frame, &[left, right]) in pcm.frames.iter_mut().zip(frames) {
            *frame = AmFrame { left, right };
        }
    }

    pub(crate) fn write_frames(bus: usize, owner: u64, token: u64, frames: &[[i16; 2]]) -> AmWriteResult {
        let mut pcm = SILENCE;
        if frames.len() > pcm.frames.len() {
            return AmWriteResult { status: INVALID, accepted: 0 };
        }
        copy_input(&mut pcm, frames);
        ffi::am_write_frames(bus, owner, token, &mut pcm, frames.len())
    }

    pub(crate) fn write_period(bus: usize, owner: u64, token: u64, frames: &[[i16; 2]]) -> u32 {
        let mut pcm = SILENCE;
        if frames.len() > pcm.frames.len() {
            return INVALID;
        }
        copy_input(&mut pcm, frames);
        ffi::am_write_period(bus, owner, token, &mut pcm, frames.len())
    }

    pub(crate) fn stage_period(bus: usize, master: u8, out: &mut [[i16; 2]]) -> AmStageResult {
        if out.len() < SILENCE.frames.len() && out.len() < bus_stats(bus).frames {
            return AmStageResult { status: INVALID, ..Default::default() };
        }
        let mut pcm = SILENCE;
        let result = ffi::am_stage_period(bus, master, &mut pcm);
        // Configuration may have changed before staging. The receipt remains available for retry.
        if out.len() < result.frames {
            return AmStageResult { status: INVALID, ..Default::default() };
        }
        for (dst, src) in out.iter_mut().zip(&pcm.frames[..result.frames]) {
            *dst = [src.left, src.right];
        }
        result
    }

    #[test]
    fn stereo_period_bounds_and_completion() {
        assert_eq!(configure(0, 1, 4, 2), OK);
        let token = open_channel(0, 1);
        assert_eq!(begin(0, 1, token), OK);
        let frames = [[5, -12], [-32768, 32767]];
        assert_eq!(write_frames(0, 1, token, &[[1, 2]; 1025]).status, INVALID);
        assert_eq!(write_period(0, 1, token, &[[1, 2]; 1025]), INVALID);
        assert_eq!(write_period(0, 1, token, &frames), OK);
        let mut out = [[7, 8]; 3];
        assert_eq!(stage_period(0, 100, &mut out[..1]).status, INVALID);
        assert_eq!(bus_stats(0).pending, 0);
        let stage = stage_period(0, 100, &mut out);
        assert_eq!((stage.status, stage.frames), (OK, 2));
        assert_eq!(out[..2], frames);
        assert_eq!(out[2], [7, 8]);
        assert_eq!(commit_period(0, stage.receipt), OK);
        assert_eq!(complete_period(0, stage.receipt), OK);
        assert_eq!(clock(0, 1, token).completed, 2);
        assert_eq!(close_channel(0, 1, token), OK);
    }
}

#[allow(dead_code)]
pub(crate) mod win64_winhttp {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/win64_winhttp_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        WhttpResult, WhttpOptions, WhttpField, WhttpPrepared, WhttpUrl, WhttpStep, WhttpPoll,
        whttp_reset as reset, whttp_shutdown as shutdown, whttp_close as close,
        whttp_parent as parent, whttp_set_option as set_option, whttp_options as options,
        whttp_write_data as write_data, whttp_prepare_pending_send as prepare_pending_send,
        whttp_redirect_download as redirect_download, whttp_store_response as store_response,
        whttp_mark_received as mark_received, whttp_available_bytes as available_bytes,
        whttp_read_data as read_data, whttp_prepare_request as prepare_request,
        whttp_normalize_service as normalize_service, whttp_submit_timeout as submit_timeout,
        whttp_deadline as deadline, whttp_worker_error as worker_error, whttp_poll as poll,
        whttp_detect_auto_proxy as detect_auto_proxy, whttp_proxy_config as proxy_config,
        whttp_read_wide_counted as read_wide_counted,
    };

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants!(u64, FIRST = 0x47000001);
    constants! { u32,
        WINHTTP_FLAG_SECURE = 0x00800000, WINHTTP_ACCESS_TYPE_NO_PROXY = 1,
        WINHTTP_QUERY_CONTENT_TYPE = 1, WINHTTP_QUERY_CONTENT_LENGTH = 5, WINHTTP_QUERY_ALLOW = 7,
        WINHTTP_QUERY_DATE = 9, WINHTTP_QUERY_EXPIRES = 10, WINHTTP_QUERY_LAST_MODIFIED = 11,
        WINHTTP_QUERY_PRAGMA = 17, WINHTTP_QUERY_STATUS_CODE = 19, WINHTTP_QUERY_STATUS_TEXT = 20,
        WINHTTP_QUERY_RAW_HEADERS = 21, WINHTTP_QUERY_RAW_HEADERS_CRLF = 22,
        WINHTTP_QUERY_CONTENT_ENCODING = 29, WINHTTP_QUERY_LOCATION = 33,
        WINHTTP_QUERY_RETRY_AFTER = 36, WINHTTP_QUERY_SERVER = 37, WINHTTP_QUERY_WWW_AUTHENTICATE = 40,
        WINHTTP_QUERY_SET_COOKIE = 43, WINHTTP_QUERY_CACHE_CONTROL = 49, WINHTTP_QUERY_ETAG = 54,
        WINHTTP_QUERY_CUSTOM = 65535, WINHTTP_QUERY_FLAG_NUMBER = 0x20000000,
        WINHTTP_QUERY_FLAG_REQUEST_HEADERS = 0x80000000, WINHTTP_OPTION_RESOLVE_TIMEOUT = 2,
        WINHTTP_OPTION_CONNECT_TIMEOUT = 3, WINHTTP_OPTION_SEND_TIMEOUT = 5,
        WINHTTP_OPTION_RECEIVE_TIMEOUT = 6, ERROR_INVALID_HANDLE = 6, ERROR_INVALID_PARAMETER = 87,
        ERROR_INSUFFICIENT_BUFFER = 122, ERROR_WINHTTP_OUT_OF_HANDLES = 12001,
        ERROR_WINHTTP_TIMEOUT = 12002, ERROR_WINHTTP_INTERNAL_ERROR = 12004,
        ERROR_WINHTTP_INVALID_URL = 12005, ERROR_WINHTTP_UNRECOGNIZED_SCHEME = 12006,
        ERROR_WINHTTP_NAME_NOT_RESOLVED = 12007, ERROR_WINHTTP_INCORRECT_HANDLE_TYPE = 12018,
        ERROR_WINHTTP_INCORRECT_HANDLE_STATE = 12019, ERROR_WINHTTP_CANNOT_CONNECT = 12029,
        ERROR_WINHTTP_CONNECTION_ERROR = 12030, ERROR_WINHTTP_HEADER_NOT_FOUND = 12150,
        ERROR_WINHTTP_INVALID_SERVER_RESPONSE = 12152, ERROR_WINHTTP_SECURE_FAILURE = 12175,
        ERROR_WINHTTP_AUTODETECTION_FAILED = 12180, DEFAULT_TIMEOUT_MS = 30000,
        WINHTTP_ADDREQ_FLAG_ADD = 0x20000000, WINHTTP_ADDREQ_FLAG_ADD_IF_NEW = 0x10000000,
        WINHTTP_ADDREQ_FLAG_REPLACE = 0x80000000, WINHTTP_ADDREQ_FLAG_COALESCE = 0x40000000,
        WINHTTP_ADDREQ_FLAG_COALESCE_WITH_COMMA = WINHTTP_ADDREQ_FLAG_COALESCE,
        WINHTTP_ADDREQ_FLAG_COALESCE_WITH_SEMICOLON = 0x01000000,
        ERROR_WINHTTP_HEADER_ALREADY_EXISTS = 12155, ERROR_WINHTTP_REDIRECT_FAILED = 12156,
    }
    constants!(i32, INTERNET_SCHEME_HTTP = 1, INTERNET_SCHEME_HTTPS = 2);

    use alloc::vec::Vec;

    macro_rules! http_calls {
        ($($name:ident($($arg:ident: $ty:ty $(=> $convert:path)?),*) -> $ret:ty = $call:ident;)+) => {
            $(
                pub(crate) fn $name($($arg: $ty),*) -> $ret {
                    $($(let $arg = $convert($arg);)?)*
                    ffi::$call($($arg),*)
                }
            )+
        };
    }

    http_calls! {
        open_session(agent: &str => str::as_bytes) -> WhttpResult = whttp_open_session;
        open_connection(session: u64, host: &str => str::as_bytes, service: u16) -> WhttpResult = whttp_open_connection;
        open_request(
            connection: u64, verb: &str => str::as_bytes, path: &str => str::as_bytes, flags: u32
        ) -> WhttpResult = whttp_open_request;
        set_user_agent(h: u64, agent: &str => str::as_bytes) -> WhttpResult = whttp_set_user_agent;
        add_request_headers(h: u64, raw: &str => str::as_bytes, modifiers: u32) -> WhttpResult
            = whttp_add_request_headers;
        send_request(h: u64, extra: &str => str::as_bytes, body: &[u8], total: u32) -> WhttpResult = whttp_send_request;
        follow_redirect(h: u64, code: u16, location: &str => str::as_bytes, hops: usize) -> WhttpResult
            = whttp_follow_redirect;
        normalize_authority(host: &str => str::as_bytes, service: u16, secure: bool, out: &mut [u8]) -> WhttpResult
            = whttp_normalize_authority;
        normalize_object_path(name: &str => str::as_bytes, out: &mut [u8]) -> WhttpResult = whttp_normalize_object_path;
        query_headers(h: u64, level: u32, custom: &str => str::as_bytes, index: u32, out: &mut [u8]) -> WhttpResult
            = whttp_query_headers;
        crack_url(
            raw: &str => str::as_bytes, size: u32, scheme: &mut [u16], host: &mut [u16],
            username: &mut [u16], password: &mut [u16], path: &mut [u16], extra: &mut [u16]
        ) -> WhttpUrl = whttp_crack_url;
        fetch_https(host: &str => str::as_bytes, path: &str => str::as_bytes, timeout_ms: u32) -> WhttpResult
            = whttp_fetch_https;
    }

    fn sized_buffer(len: usize) -> Result<Vec<u8>, u32> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| 8u32)?;
        bytes.resize(len, 0);
        Ok(bytes)
    }

    /// Collect a byte result using an empty buffer to query capacity.
    pub(crate) fn collect_bytes(mut write: impl FnMut(&mut [u8]) -> WhttpResult) -> Result<Vec<u8>, u32> {
        let mut bytes = Vec::new();
        let mut result = write(&mut bytes);
        if result.error == ERROR_INSUFFICIENT_BUFFER {
            bytes = sized_buffer(usize::try_from(result.value).map_err(|_| 8u32)?)?;
            result = write(&mut bytes);
        }
        if result.error != 0 {
            return Err(result.error);
        }
        if result.value > bytes.len() as u64 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        bytes.truncate(result.value as usize);
        Ok(bytes)
    }

    /// Host, authority, method, path, CRLF headers and binary body in field order.
    pub(crate) fn prepared_bytes(h: u64) -> Result<(WhttpPrepared, Vec<u8>), u32> {
        let mut meta = prepare_request(h, &mut []);
        let mut bytes = Vec::new();
        if meta.error == ERROR_INSUFFICIENT_BUFFER {
            bytes = sized_buffer(meta.required)?;
            meta = prepare_request(h, &mut bytes);
        }
        if meta.error != 0 {
            return Err(meta.error);
        }
        bytes.truncate(meta.required);
        Ok((meta, bytes))
    }

    #[test]
    fn utf8_path_buffer_size() {
        let path = collect_bytes(|out| normalize_object_path("/a b/é#fragment", out)).unwrap();
        assert_eq!(path, b"/a%20b/%C3%A9");
    }

    #[test]
    fn request_and_response_bytes() {
        let session = open_session("client").value;
        let connection = open_connection(session, "example.org", 443).value;
        let h = open_request(connection, "POST", "/test", WINHTTP_FLAG_SECURE).value;
        let body = [0, 0xff, 1];
        assert_eq!(send_request(h, "", &body, 3).value, 1);
        let (meta, data) = prepared_bytes(h).unwrap();
        assert_eq!(&data[..meta.host], b"example.org");
        assert_eq!(&data[meta.required - meta.body..], &body);
        let fields = [WhttpField { name: 1, value: 2 }];
        assert_eq!(store_response(h, 200, &fields, b"Xab", &body).error, 0);
        assert_eq!(mark_received(h).error, 0);
        let value = collect_bytes(|out| query_headers(h, WINHTTP_QUERY_CUSTOM, "X", 0, out)).unwrap();
        assert_eq!(value, b"a\0b\0");
        let mut out = [0; 4];
        assert_eq!(read_data(h, &mut out).value, 3);
        assert_eq!(out[..3], body);
        shutdown();
    }
}

#[allow(dead_code)]
pub(crate) mod win64_gdi {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/win64_gdi_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        Rect, Paint, Snapshot, Buffer, DeleteObjectOutcome, Point, Bytes, PointResult, BoxResult,
        DibFormat, Palette, DibSectionMeta, Extent, TriVertex, TextResult, Metrics, TextRun, Glyph,
        SelectedDib,
        wgdi_reset as reset, wgdi_shutdown as shutdown, wgdi_get_stock_object as get_stock_object,
        wgdi_get_dc as get_dc, wgdi_get_window_dc as get_window_dc, wgdi_get_dc_ex as get_dc_ex,
        wgdi_begin_paint as begin_paint, wgdi_end_paint as end_paint, wgdi_release_dc as release_dc,
        wgdi_create_compatible_dc as create_compatible_dc, wgdi_delete_dc as delete_dc,
        wgdi_save_dc as save_dc, wgdi_restore_dc as restore_dc,
        wgdi_ensure_window_surface as ensure_window_surface, wgdi_window_from_dc as window_from_dc,
        wgdi_present_target as present_target, wgdi_forget_window as forget_window,
        wgdi_drawn_bytes as drawn_bytes, wgdi_select_object as select_object,
        wgdi_delete_object as delete_object, wgdi_get_object_type as get_object_type,
        wgdi_get_current_object as get_current_object,
        wgdi_create_brush_indirect as create_brush_indirect,
        wgdi_create_solid_brush as create_solid_brush, wgdi_create_pen as create_pen,
        wgdi_create_pen_indirect as create_pen_indirect, wgdi_create_font as create_font,
        wgdi_font_size as font_size, wgdi_get_device_caps as get_device_caps,
        wgdi_get_bk_color as get_bk_color, wgdi_set_bk_color as set_bk_color,
        wgdi_get_text_color as get_text_color, wgdi_set_text_color as set_text_color,
        wgdi_get_dc_brush_color as get_dc_brush_color,
        wgdi_set_dc_brush_color as set_dc_brush_color, wgdi_get_dc_pen_color as get_dc_pen_color,
        wgdi_set_dc_pen_color as set_dc_pen_color, wgdi_get_text_align as get_text_align,
        wgdi_set_text_align as set_text_align, wgdi_get_bk_mode as get_bk_mode,
        wgdi_set_bk_mode as set_bk_mode, wgdi_get_map_mode as get_map_mode,
        wgdi_set_map_mode as set_map_mode, wgdi_get_rop2 as get_rop2, wgdi_set_rop2 as set_rop2,
        wgdi_get_stretch_blt_mode as get_stretch_blt_mode,
        wgdi_set_stretch_blt_mode as set_stretch_blt_mode, wgdi_get_view_org_ex as get_view_org_ex,
        wgdi_set_view_org_ex as set_view_org_ex, wgdi_get_window_org_ex as get_window_org_ex,
        wgdi_set_window_org_ex as set_window_org_ex,
        wgdi_get_current_position as get_current_position, wgdi_move_to as move_to,
        wgdi_create_rect_rgn as create_rect_rgn, wgdi_set_rect_rgn as set_rect_rgn,
        wgdi_get_rgn_box as get_rgn_box, wgdi_equal_rgn as equal_rgn, wgdi_offset_rgn as offset_rgn,
        wgdi_combine_rgn as combine_rgn, wgdi_pt_in_region as pt_in_region,
        wgdi_rect_in_region as rect_in_region, wgdi_ext_select_clip_rgn as ext_select_clip_rgn,
        wgdi_select_clip_rgn as select_clip_rgn, wgdi_intersect_clip_rect as intersect_clip_rect,
        wgdi_exclude_clip_rect as exclude_clip_rect, wgdi_get_clip_box as get_clip_box,
        wgdi_get_clip_rgn as get_clip_rgn, wgdi_validate_surface_dims as validate_surface_dims,
        wgdi_dib_row_stride as dib_row_stride, wgdi_bitmap_stride as bitmap_stride,
        wgdi_default_bitfields_for_bpp as default_bitfields_for_bpp,
        wgdi_create_compatible_bitmap as create_compatible_bitmap, wgdi_copy_bitmap as copy_bitmap,
        wgdi_dib_meta as dib_meta, wgdi_query_dibits as query_dibits, wgdi_fill_rect as fill_rect,
        wgdi_frame_rect as frame_rect, wgdi_invert_rect as invert_rect,
        wgdi_stretch_blt as stretch_blt, wgdi_transparent_blt as transparent_blt,
        wgdi_alpha_blend as alpha_blend, wgdi_bit_blt as bit_blt, wgdi_pat_blt as pat_blt,
        wgdi_set_pixel as set_pixel, wgdi_get_pixel as get_pixel, wgdi_line_to as line_to,
        wgdi_rectangle as rectangle, wgdi_round_rect as round_rect, wgdi_ellipse as ellipse,
        wgdi_text_anchor as text_anchor, wgdi_dc_dib_meta as dc_dib_meta,
        wgdi_window_size as window_size, wgdi_paint_message as paint_message,
        wgdi_apply_damage as apply_damage, wgdi_flush as flush,
    };

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants! { u32,
        BLACK = 0xff000000, INVALID = 0xffffffff, SRCCOPY = 0xcc0020, PATCOPY = 0xf00021,
        DSTINVERT = 0x550009, RASTER = 0, KEY = 1, ALPHA = 2, PEN = 1, BRUSH = 2, FONT = 6, BITMAP = 7,
        REGION = 8,
    }
    constants! { i32,
        RGN_AND = 1, RGN_OR = 2, RGN_XOR = 3, RGN_DIFF = 4, RGN_COPY = 5, ERROR = 0, NULLREGION = 1,
        SIMPLEREGION = 2, COMPLEXREGION = 3,
    }
    constants!(u64, STOCK = 0x49000000, DEFAULT_BITMAP = 0x49000020, DESKTOP = 0x7fff00000001);

    fn bytes(data: &[u8]) -> Bytes {
        Bytes { ptr: data.as_ptr(), len: data.len() }
    }

    fn face_bytes(face: &str) -> Bytes {
        bytes(face.as_bytes())
    }

    fn buffer(data: &mut [u8]) -> Buffer {
        Buffer { ptr: data.as_mut_ptr(), len: data.len() }
    }

    fn colors(data: &[u32]) -> Palette {
        Palette { ptr: data.as_ptr(), len: data.len() }
    }

    #[derive(Clone, Copy, Default)]
    pub(crate) struct Run<'a> {
        pub glyphs: &'a [Glyph],
        pub mask: &'a [u8],
        pub dx: &'a [i32],
    }

    impl Run<'_> {
        fn raw(self) -> TextRun {
            TextRun {
                glyphs: self.glyphs.as_ptr(),
                count: self.glyphs.len(),
                mask: bytes(self.mask),
                dx: self.dx.as_ptr(),
                units: self.dx.len(),
            }
        }
    }

    macro_rules! gdi_call {
        ($call:ident($($arg:expr),* $(,)?)) => {
            // SAFETY: Each pointer borrows its stated slice for this call. Outputs are exclusive.
            unsafe { ffi::$call($($arg),*) }
        };
    }

    // A slice passed as a pointer and a count always supplies its own length.
    macro_rules! gdi_calls {
        ($($name:ident($($arg:ident: $ty:ty $(=> $convert:path)? $(as ($ptr:ident, len))?),*)
            -> $ret:ty = $call:ident;)+) => {
            $(
                pub(crate) fn $name($($arg: $ty),*) -> $ret {
                    $($(let $arg = $convert($arg);)?)*
                    gdi_call!($call($($arg $(.$ptr(), $arg.len())?),*))
                }
            )+
        };
    }

    gdi_calls! {
        reset_and_drain_dib_pointers(out: &mut [u64] as (as_mut_ptr, len)) -> usize
            = wgdi_reset_and_drain_dib_pointers;
        snapshot_window_surface(hwnd: u64, out: &mut [u8] => buffer) -> Snapshot = wgdi_snapshot_window_surface;
        get_object(h: u64, wide: bool, out: &mut [u8] => buffer) -> usize = wgdi_get_object;
        create_font_info(
            height: i32, weight: i32, italic: bool, underline: bool, strikeout: bool, charset: u8,
            face: &str => face_bytes
        ) -> u64 = wgdi_create_font_info;
        create_font_indirect(data: &[u8] => bytes, wide: bool) -> u64 = wgdi_create_font_indirect;
        ext_create_region(rects: &[Rect] as (as_ptr, len)) -> u64 = wgdi_ext_create_region;
        get_region_data(h: u64, out: &mut [u8] => buffer) -> usize = wgdi_get_region_data;
        region_from_data(transform: u64, data: &[u8] => bytes) -> u64 = wgdi_region_from_data;
        create_dib_section(f: DibFormat, bits_ptr: u64, palette: &[u32] => colors) -> u64 = wgdi_create_dib_section;
        create_dibitmap(
            w: i32, h: i32, init: u32, usage: u32, f: DibFormat, bits: &[u8] => bytes,
            palette: &[u32] => colors
        ) -> u64 = wgdi_create_dibitmap;
        sync_from_dib(h: u64, bits: &[u8] => bytes, alpha: bool) -> bool = wgdi_sync_from_dib;
        sync_to_dib(h: u64, out: &mut [u8] => buffer) -> bool = wgdi_sync_to_dib;
        get_dibits(
            h: u64, start: u32, count: u32, out: &mut [u8] => buffer, f: DibFormat,
            palette: &[u32] => colors
        ) -> i32 = wgdi_get_dibits;
        set_dibits(
            h: u64, start: u32, count: u32, bits: &[u8] => bytes, f: DibFormat,
            palette: &[u32] => colors
        ) -> i32 = wgdi_set_dibits;
        set_dibits_to_device(
            dc: u64, dest: Extent, x: i32, y: i32, start: u32, count: u32, bits: &[u8] => bytes,
            f: DibFormat, palette: &[u32] => colors
        ) -> i32 = wgdi_set_dibits_to_device;
        stretch_dibits(
            dc: u64, dest: Extent, src: Extent, rop: u32, bits: &[u8] => bytes, f: DibFormat,
            palette: &[u32] => colors
        ) -> i32 = wgdi_stretch_dibits;
        decode_row(
            bits: &[u8] => bytes, out: &mut [u32] as (as_mut_ptr, len), f: DibFormat,
            palette: &[u32] => colors
        ) -> bool = wgdi_decode_row;
        encode_row(
            pixels: &[u32] as (as_ptr, len), out: &mut [u8] => buffer, f: DibFormat,
            palette: &[u32] => colors
        ) -> bool = wgdi_encode_row;
        bitmap_info(header: &[u8] => bytes) -> DibSectionMeta = wgdi_bitmap_info;
        query_bitmap_header(h: u64, header: &mut [u8] => buffer) -> bool = wgdi_query_bitmap_header;
        polygon(dc: u64, points: &[Point] as (as_ptr, len)) -> bool = wgdi_polygon;
        polyline(dc: u64, points: &[Point] as (as_ptr, len)) -> bool = wgdi_polyline;
        gradient_fill(
            dc: u64, vertices: &[TriVertex] as (as_ptr, len), mesh: &[u32] as (as_ptr, len), mode: u32
        ) -> bool = wgdi_gradient_fill;
        decode_ansi(data: &[u8] => bytes, out: &mut [u32] as (as_mut_ptr, len)) -> usize = wgdi_decode_ansi;
        decode_units(units: &[u16] as (as_ptr, len), indexed: bool, out: &mut [u32] as (as_mut_ptr, len)) -> usize
            = wgdi_decode_units;
        draw_text(
            dc: u64, metrics: Metrics, run: Run<'_> => Run::raw, xy: Point, area: Rect, flags: u32,
            formatted: bool
        ) -> TextResult = wgdi_draw_text;
        text_extent(metrics: Metrics, glyphs: &[Glyph] as (as_ptr, len)) -> Point = wgdi_text_extent;
        text_metrics(metrics: Metrics, wide: bool, out: &mut [u8] => buffer) -> bool = wgdi_text_metrics;
        enum_font(metrics: Metrics, filter: &[u8] => bytes, index: u32, out: &mut [u8] => buffer) -> bool
            = wgdi_enum_font;
        glyph_outline(glyph: Glyph, fmt: u32, coverage: &[u8] => bytes, out: &mut [u8] => buffer) -> u32
            = wgdi_glyph_outline;
        glyph_metrics(glyph: Glyph, out: &mut [u8] => buffer) -> bool = wgdi_glyph_metrics;
        char_widths(glyphs: &[Glyph] as (as_ptr, len), abc: bool, out: &mut [i32] as (as_mut_ptr, len)) -> bool
            = wgdi_char_widths;
    }

    pub(crate) fn create_bitmap(
        w: i32, h: i32, planes: u32, bpp: u32, bits: Option<&[u8]>,
    ) -> u64 {
        // Only a null span requests a bitmap without initial pixels.
        let input = bits.map_or(Bytes { ptr: core::ptr::null(), len: 0 }, bytes);
        gdi_call!(wgdi_create_bitmap(w, h, planes, bpp, input))
    }

    pub(crate) fn glyph_indices(glyphs: &[Glyph], flags: u32, out: &mut [u16]) -> u32 {
        if out.len() < glyphs.len() {
            return INVALID;
        }
        gdi_call!(wgdi_glyph_indices(glyphs.as_ptr(), glyphs.len(), flags, out.as_mut_ptr()))
    }

    #[test]
    fn decode_uses_separate_input_and_output_lengths() {
        let units = [0xd83d, 0xde00, 0x41];
        let mut out = [7; 3];
        assert_eq!(decode_units(&units, false, &mut out[..1]), 2);
        assert_eq!(out, [0x1f600, 7, 7]);
        assert_eq!(decode_units(&units, true, &mut out), 3);
        assert_eq!(out, units.map(u32::from));
    }

    #[test]
    fn glyph_output_bounds() {
        let glyphs = [Glyph { id: 33, ..Default::default() }, Glyph::default()];
        let mut out = [7; 3];
        assert_eq!(glyph_indices(&glyphs, 1, &mut out[..1]), INVALID);
        assert_eq!(out, [7; 3]);
        assert_eq!(glyph_indices(&glyphs, 1, &mut out), 2);
        assert_eq!(out, [33, u16::MAX, 7]);
    }

    #[test]
    fn bitmap_and_region_buffers() {
        assert_eq!(create_bitmap(1, 1, 1, 32, Some(&[])), 0);
        assert_ne!(create_bitmap(1, 1, 1, 32, None), 0);
        let mut pixels = [0; 2];
        let f = default_bitfields_for_bpp(8);
        let palette = [0x112233, 0x445566];
        assert!(decode_row(&[1, 0], &mut pixels, f, &palette));
        assert_eq!(pixels, [BLACK | palette[1], BLACK | palette[0]]);
        let mut row = [0; 2];
        assert!(encode_row(&pixels, &mut row, f, &palette));
        assert_eq!(row, [1, 0]);
        let region = ext_create_region(&[Rect { left: 0, top: 1, right: 3, bottom: 4 }]);
        let mut data = [0; 48];
        assert_eq!(get_region_data(region, &mut data), data.len());
        assert!(equal_rgn(region, region_from_data(0, &data)));
        shutdown();
    }
}

#[allow(dead_code)]
pub(crate) mod intel_dp_aux {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/intel_dp_aux_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        Route, Link, Ratios, TrainingPlan, Packet, Training, Fault, Light, State, Sample, Block,
        Completion, Mode, Surface, Cursor, Command, EdpBacklightCaps, FrameStamp, MemoryTiming,
        PlaneWatermarks, Rect, Psr2SelectiveUpdate, Damage, Reply,
        idpa_route as route, idpa_link as link, idpa_stream_m_n as stream_m_n, idpa_plan as plan,
        idpa_setting as setting, idpa_advance as advance, idpa_inspect as inspect,
        idpa_protocol as protocol, idpa_brightness_mode as brightness_mode,
        idpa_luminance as luminance, idpa_step_nits as step_nits, idpa_brightness as brightness,
        idpa_pkg_c_latency as pkg_c_latency, idpa_watermark as watermark,
        idpa_compute_lp_watermarks as compute_lp_watermarks, idpa_ddb as ddb, idpa_psr2 as psr2,
        idpa_control as control, idpa_header as header, idpa_reply as reply,
    };

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants! { u32,
        ABSENT = 1, UNAVAILABLE = 2, BUSY = 3, SIZE = 4, TIMEOUT = 5, STATUS = 6, NACK = 7, DEFER = 8,
        INVALID = 9, BOUNDS = 10, CONFIG = 11, CR = 12, EQ = 13, INTERVAL = 14, CLOCK = 15,
        ADDRESS = 16, ACTIVE = 17, RESPONSE = 18, IO = 19,
        ON = 0x80000000, POWER = 0x80000,
        TRAIN = 1, START = 2, STOP = 3, RELEASE = 4, ARM = 5, PRESENT = 6, POLL = 7, RETIRE = 8, CURSOR = 9,
        RETIME = 10, SYMBOLS = 11, CLOCK_ON = 12, CLOCK_OFF = 13, PREPARE = 14, EDID = 15, UNLOCK = 16,
        NITS = 1, PWM16 = 2, PWM8 = 3,
    }

    unsafe extern "C" fn access<F: FnMut(u32, u32, u32) -> Sample>(
        ctx: u64, op: u32, reg: u32, value: u32,
    ) -> Sample {
        // SAFETY: Each call borrows the callback exclusively until all bus operations finish.
        let callback = unsafe { &mut *(ctx as *mut F) };
        callback(op, reg, value)
    }

    macro_rules! bus_calls {
        ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty = $call:ident;)+) => {
            $(
                pub(crate) fn $name<F: FnMut(u32, u32, u32) -> Sample>(
                    io: &mut F, $($arg: $ty),*
                ) -> $ret {
                    let bus = ffi::Bus { ctx: core::ptr::from_mut(io) as u64, access: Some(access::<F>) };
                    // SAFETY: The bus is synchronous and neither field is retained.
                    unsafe { ffi::$call(bus, $($arg),*) }
                }
            )+
        };
    }

    bus_calls! {
        acquire(dvo: u32, aux: u32, legacy: bool, modern: bool, rev: bool, known: bool, nits: u32) -> State = idpa_acquire;
        execute(key: u64, cmd: Command) -> Completion = idpa_execute;
        set_brightness(ctl: u32, kind: u32, level: u16) -> Fault = idpa_set_brightness;
        clamp_panel(ctl: u32, enable: bool, known: bool, nits: u32) -> Light = idpa_clamp_panel;
        write_luminance(ctl: u32, millinits: u32) -> Light = idpa_write_luminance;
        poll_linear(pipe: u32, address: u32, modern: bool) -> FrameStamp = idpa_poll_linear;
        exchange(ctl: u32, tx: Packet, capacity: u32) -> Reply = idpa_exchange;
        dpcd(ctl: u32, addr: u32, data: Packet, writing: bool, retry: bool) -> Reply = idpa_dpcd;
        edid_block(ctl: u32, block: u32) -> Block = idpa_edid_block;
    }

    #[test]
    fn frame_time_from_bus() {
        let mut reads = 0;
        let stamp = poll_linear(&mut |op, reg, _| {
            let value = match (op, reg) {
                (0, 0x701ac) => 0x4000,
                (0, 0x70048) => { reads += 1; 8 }
                (0, 0x44070) => 10,
                (2, _) => 9000,
                _ => 0,
            };
            Sample { value, fault: 0 }
        }, 0, 0x4000, false);
        assert_eq!((stamp.error.code, stamp.ready, stamp.ns, reads), (0, true, 7000, 2));
    }
}

#[allow(dead_code)]
pub(crate) mod intel_display_ctrl {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/intel_display_ctrl_ffi.rs"));
    }
    #[allow(unused)]
    pub(crate) use ffi::*;

    macro_rules! constants {
        ($($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: u32 = $value;)+
        };
    }
    constants! {
        ON = 0x80000000, ACTIVE = 1, ADDRESS = 2, CLOCK = 3, RESPONSE = 4, READBACK = 5,
        UNAVAILABLE = 6, TIMEOUT = 7, CORE_CLOCK = 8, SURFACE = 9, NITS = 1, PWM16 = 2, PWM8 = 3,
        END = 0, SKIP = 1, ERROR = 2, WRITE = 3, UPDATE = 4, CHECK = 5, WAIT = 6, VERIFY = 7,
        READ = 8, RAW = 9, FRAME = 10, PIN = 11, ACK = 12, STABLE = 13, DELAY = 14, STATE = 15,
        BYTE_READ = 16, BYTE_WRITE = 17, BYTE_UPDATE = 18, BYTE_VERIFY = 19, DPCD_READ = 20, DPCD_WRITE = 21,
        ACQUIRE = 1, RETAIN = 2, DROP_REF = 3, OPEN = 4, PLAN = 5, COMMIT = 6, CANCEL = 7,
        RETIRE = 8, CLOSE = 9, RELEASE = 10, FINISH = 11,
    }

    #[test]
    fn phy_response() {
        assert_eq!(idc_response(3, 0xa05a0000).value, 90);
        assert_eq!(idc_response(3, 0xa05a8000).value, RESPONSE);
        assert_eq!(idc_response(2, 0xa0000000).op, ERROR);
    }
}

#[allow(dead_code)]
pub(crate) mod intel_gpu_exec {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/intel_gpu_exec_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        Mapping, Packet, RcsCmd, RcsResult, Sample, Scratch, TreeCmd, TreeResult, ZeroRange,
        igpu_open as open, igpu_close as close, igpu_wait as wait,
    };

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants! { u64, PAGE = 4096, LARGE = 2097152, VA = 0x1000000000000, DMA = 0x10000000000 }
    constants! { u32,
        ARENA = 1, ADDRESS = 2, CACHE = 3, OVERLAP = 4, CAPACITY = 5, IO = 6, LOST = 7, BUSY = 8,
        PENDING = 9, COMMAND = 10, IDLE = 11, SEQUENCE = 12, CLOCK = 13, TIMEOUT = 14,
        IRQ_COUNT = 15, IDENTITY = 16,
        BUILD = 1, REPLACE = 2, REBUILD = 3, MAP = 4, UNMAP = 5, SET_POOL = 6, SET_SCRATCH = 7,
        INVALIDATE = 8, SAVE = 9, ACTIVATE = 10, VIEW = 11,
        SUBMIT = 1, PREFIX = 2, SEAL = 3, STREAM = 4, FLUSH = 5, EXECUTE = 6, POLL = 7, RETIRE = 8,
        REAP = 9, POLL_STREAM = 10, RETIRE_STREAM = 11, INSPECT = 12,
        KICK = 1, FENCE = 2, IRQ = 3, ACK = 4, TRY_ACK = 5, NOW = 6, RELAX = 7, WAIT = 8,
        STALL = 9, FENCE_SLOT = 10,
    }

    pub(crate) trait RcsIo {
        fn publish(&mut self, packet: &Packet) -> u32;
        fn step(&mut self, op: u32, a: u64, b: u64, c: u64, d: u64) -> Sample;
    }

    macro_rules! callback {
        ($name:ident [$($bound:tt)*] ($io:ident, $($arg:ident: $ty:ty),+) -> $ret:ty $body:block) => {
            unsafe extern "C" fn $name<T: $($bound)*>(ctx: u64, $($arg: $ty),+) -> $ret {
                // SAFETY: Each step has exclusive access to T. The packet lives through publish.
                unsafe {
                    let $io = &mut *(ctx as *mut T);
                    $body
                }
            }
        };
    }
    struct BytesCtx<'a, F> {
        ptr: *const u8,
        len: usize,
        io: &'a mut F,
    }
    trait BytesIo {
        fn ptr_len(&self) -> (*const u8, usize);
        fn step(&mut self, op: u32, bytes: &[u8]) -> Sample;
    }
    impl<F: FnMut(u32, &[u8]) -> Sample> BytesIo for BytesCtx<'_, F> {
        fn ptr_len(&self) -> (*const u8, usize) { (self.ptr, self.len) }
        fn step(&mut self, op: u32, bytes: &[u8]) -> Sample { (self.io)(op, bytes) }
    }
    callback!(update[FnMut(u32, u64) -> Sample](io, op: u32, bytes: u64) -> Sample { io(op, bytes) });
    callback!(update_bytes[BytesIo](io, op: u32, bytes: u64) -> Sample {
        let (ptr, len) = io.ptr_len();
        let n = usize::try_from(bytes).unwrap_or(len).min(len);
        io.step(op, core::slice::from_raw_parts(ptr, n))
    });
    callback!(publish[RcsIo](io, packet: *const Packet) -> u32 { io.publish(&*packet) });
    callback!(step[RcsIo](io, op: u32, a: u64, b: u64, c: u64, d: u64) -> Sample {
        io.step(op, a, b, c, d)
    });

    fn tree_raw(
        key: u64, cmd: TreeCmd, arena: (*mut u64, usize), maps: &[Mapping], work: &mut [u64],
        dirty: &mut [usize], io: ffi::UpdateIo,
    ) -> TreeResult {
        // SAFETY: DerpL finishes all updates before returning and retains no pointers or callback.
        unsafe {
            ffi::raw::igpu_tree(
                key, cmd,
                ffi::dl_slice_62 { ptr: arena.0, len: arena.1 },
                ffi::dl_slice_63 { ptr: maps.as_ptr(), len: maps.len() },
                ffi::dl_slice_62 { ptr: work.as_mut_ptr(), len: work.len() },
                ffi::dl_slice_64 { ptr: dirty.as_mut_ptr(), len: dirty.len() },
                io,
            )
        }
    }

    pub(crate) fn tree<F: FnMut(u32, u64) -> Sample>(
        key: u64, cmd: TreeCmd, arena: &mut [u64], maps: &[Mapping], work: &mut [u64],
        dirty: &mut [usize], io: &mut F,
    ) -> TreeResult {
        let io = ffi::UpdateIo { ctx: core::ptr::from_mut(io) as u64, step: Some(update::<F>) };
        tree_raw(key, cmd, (arena.as_mut_ptr(), arena.len()), maps, work, dirty, io)
    }

    pub(crate) fn tree_bytes<F: FnMut(u32, &[u8]) -> Sample>(
        key: u64, cmd: TreeCmd, arena: &mut [u8], maps: &[Mapping], work: &mut [u64],
        dirty: &mut [usize], io: &mut F,
    ) -> TreeResult {
        let arena: &mut [u8] = if arena.len() % 8 == 0 { arena } else { &mut [] };
        if (arena.as_ptr() as usize) % 8 == 0 {
            let ptr = arena.as_mut_ptr();
            let mut ctx = BytesCtx { ptr: ptr as *const u8, len: arena.len(), io };
            let cb = ffi::UpdateIo {
                ctx: core::ptr::from_mut(&mut ctx) as u64,
                step: Some(update_bytes::<BytesCtx<'_, F>>),
            };
            tree_raw(key, cmd, (ptr.cast::<u64>(), arena.len() / 8), maps, work, dirty, cb)
        } else {
            let mut aligned: alloc::vec::Vec<u64> = arena
                .chunks_exact(8)
                .map(|c| u64::from_ne_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
                .collect();
            let ptr = aligned.as_mut_ptr();
            let mut ctx = BytesCtx { ptr: ptr.cast::<u8>(), len: arena.len(), io };
            let cb = ffi::UpdateIo {
                ctx: core::ptr::from_mut(&mut ctx) as u64,
                step: Some(update_bytes::<BytesCtx<'_, F>>),
            };
            let result = tree_raw(key, cmd, (ptr, aligned.len()), maps, work, dirty, cb);
            for (dst, word) in arena.chunks_exact_mut(8).zip(&aligned) {
                dst.copy_from_slice(&word.to_ne_bytes());
            }
            result
        }
    }

    pub(crate) fn rcs<T: RcsIo>(key: u64, cmd: RcsCmd, io: &mut T) -> RcsResult {
        let io = ffi::RcsIo {
            ctx: core::ptr::from_mut(io) as u64, publish: Some(publish::<T>), step: Some(step::<T>),
        };
        // SAFETY: Queue dispatch calls publish and step serially and retains neither callback.
        unsafe { ffi::igpu_rcs(key, cmd, io) }
    }

    #[test]
    fn tree_and_queue_callbacks() {
        let key = open();
        assert_ne!(key, 0);
        let cmd = TreeCmd { op: REPLACE, dma: 0x10000000, ..Default::default() };
        let map = Mapping { dma: 0x20000000, bytes: PAGE, ..Default::default() };
        let mut written = 0;
        let result = tree(key, cmd, &mut [0; 2048], &[map], &mut [], &mut [], &mut |op, bytes| {
            if op == 2 { written = bytes; }
            Sample { value: u64::from(op), fault: 0 }
        });
        assert_eq!((result.code, result.disabled, written, result.invalidated), (0, 1, 4 * PAGE, 3));

        struct Ring(u32);
        impl RcsIo for Ring {
            fn publish(&mut self, packet: &Packet) -> u32 {
                self.0 = packet.tail;
                0
            }
            fn step(&mut self, op: u32, _: u64, _: u64, _: u64, _: u64) -> Sample {
                let value = match op {
                    KICK => u64::from(self.0),
                    IRQ => u64::from(self.0 != 0),
                    FENCE => 7,
                    ACK => 0x80000001,
                    _ => 0,
                };
                Sample { value, fault: 0 }
            }
        }
        let cmd = RcsCmd { op: SUBMIT, batch: 0x101080, status: 0x7400000, sequence: 7, offset: 64 };
        let mut ring = Ring(0);
        let queue = rcs(key, cmd, &mut ring);
        assert_eq!((queue.code, queue.pending), (0, 7));
        assert_eq!(wait(7, queue.pending, false, 0), 1);
        let done = rcs(key, RcsCmd { op: POLL, ..cmd }, &mut ring);
        assert_eq!((done.code, done.scheduled, done.retired, done.idle), (0, 160, 7, true));
        assert!(!close(key, false));
        assert!(close(key, true));
    }
}

#[allow(dead_code)]
pub(crate) mod nvidia_gpu_ctrl {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/nvidia_gpu_ctrl_ffi.rs"));
    }
    #[allow(unused)]
    pub(crate) use ffi::*;

    macro_rules! constants {
        ($($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: u32 = $value;)+
        };
    }
    constants! {
        BOUNDS = 1, ADDRESS = 2, HEADER = 3, COUNTER = 4, PACKET = 5, SEQUENCE = 6,
        TIMEOUT = 7, CLOCK = 8, BUSY = 9, FAULT = 10, GRAPHICS = 0xc797, COMPUTE = 0xc7c0, COPY = 0xc7b5,
    }
    pub(crate) const LIMIT: u64 = 0x10000000000;

    #[test]
    fn display_extent_and_rpc_checksum() {
        assert_eq!(nvctrl_extent(65, 64), 20480);
        assert_eq!(nvctrl_checksum(b"123456789"), 0xcbf43926);
    }
}

#[allow(dead_code)]
pub(crate) mod win64_crypto {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/win64_crypto_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        WcryResult, WcryPlan,
        wcry_reset as reset, wcry_shutdown as shutdown, wcry_open as open, wcry_close as close,
        wcry_get as get, wcry_set as set, wcry_acquire as acquire, wcry_release as release,
        wcry_create as create, wcry_legacy_create as legacy_create, wcry_update as update,
        wcry_finish as finish, wcry_param as param, wcry_destroy as destroy,
        wcry_generate as generate, wcry_destroy_key as destroy_key, wcry_plan as plan,
        wcry_crypt as crypt, wcry_control as control, wcry_drain as drain,
        wcry_system_store as system_store, wcry_event_register as event_register,
        wcry_event_status as event_status, wcry_sspi_table as sspi_table,
        wcry_sspi_status as sspi_status, wcry_install as install, wcry_dpapi as dpapi,
        wcry_chain as chain, wcry_policy as policy, wcry_root as root,
    };

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants! { u32,
        CBC = 1, ECB = 2, GCM = 3, INVALID = 0xc000000d, SMALL = 0xc0000023, AUTH = 0xc000a002,
        MD5 = 0x8003, SHA1 = 0x8004, SHA256 = 0x800c, SHA384 = 0x800d, SHA512 = 0x800e,
        BAD = 0xc0000008, MISSING = 0xc0000225, OOM = 0xc0000017,
    }

    #[test]
    fn sha256_handle_and_buffer() {
        let provider = open(b"SHA256", 0);
        assert_eq!(provider.error, 0);
        let hash = create(provider.value, &[]);
        assert_eq!(hash.error, 0);
        assert_eq!(update(hash.value, 0, b"abc"), 0);
        let mut digest = [0; 32];
        assert_eq!(finish(hash.value, &mut digest[..31]).error, SMALL);
        assert_eq!(finish(hash.value, &mut digest), WcryResult { value: 32, error: 0 });
        assert_eq!(digest, [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
            0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
        ]);
        assert_eq!(destroy(hash.value, 0), 0);
        assert_eq!(close(provider.value), 0);
        shutdown();
    }
}

#[allow(dead_code)]
pub(crate) mod win64_crt_locale {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/win64_crt_locale_ffi.rs"));
    }
    use core::{marker::PhantomData, ptr, slice};
    #[allow(unused)]
    pub(crate) use ffi::{
        Reply, wcrt_convert as convert, wcrt_map as map, wcrt_compare as compare, wcrt_parse as parse,
        wcrt_locale as locale, wcrt_class as class, wcrt_string as string, wcrt_state as state,
        wcrt_text as text, wcrt_open as open, wcrt_io as io, wcrt_address as address, wcrt_math as math,
    };
    pub(crate) const BAD: u32 = 0x110000;

    macro_rules! crt_call {
        ($call:ident($($arg:expr),* $(,)?)) => {
            // SAFETY: Buffers and callback contexts are borrowed for this call only.
            // Allocation operations consume only pointers owned by Memory.
            unsafe { ffi::$call($($arg),*) }
        };
    }

    #[repr(transparent)]
    pub(crate) struct Slot<'a>(ffi::Slot, PhantomData<&'a mut [u8]>);
    impl<'a> Slot<'a> {
        pub(crate) fn scalar(value: u64) -> Self {
            Self(ffi::Slot { value, data: ptr::null_mut(), len: 0 }, PhantomData)
        }
        pub(crate) fn buffer(value: u64, bytes: &'a mut [u8]) -> Self {
            Self(ffi::Slot { value, data: bytes.as_mut_ptr(), len: bytes.len() }, PhantomData)
        }
        fn raw<'s>(args: &'s mut [Self]) -> &'s [ffi::Slot] {
            // SAFETY: Transparent layout, with exclusive access to each backing slice.
            unsafe { slice::from_raw_parts(args.as_ptr().cast(), args.len()) }
        }
    }
    pub(crate) fn format(mode: u32, fmt: &[u8], args: &mut [Slot<'_>], dst: &mut [u8]) -> Reply {
        crt_call!(wcrt_format(mode, fmt, Slot::raw(args), dst))
    }
    pub(crate) fn scan(src: &[u8], fmt: &[u8], args: &mut [Slot<'_>]) -> Reply {
        crt_call!(wcrt_scan(src, fmt, Slot::raw(args)))
    }

    #[derive(Default)]
    pub(crate) struct Memory(*mut u8);
    impl Memory {
        pub(crate) fn address(&self) -> usize { self.0 as usize }
        pub(crate) fn resize(&mut self, n: usize) -> bool {
            let p = crt_call!(wcrt_memory(2, self.0, ptr::null(), n, 0));
            if p.is_null() { return false; }
            self.0 = p;
            true
        }
    }
    impl Drop for Memory {
        fn drop(&mut self) {
            crt_call!(wcrt_memory(3, self.0, ptr::null(), 0, 0));
        }
    }
    pub(crate) fn memory(op: u32, src: &[u8], n: usize, arg: usize) -> Option<Memory> {
        if !matches!(op, 0 | 1 | 4 | 7) || (op == 7 && n > src.len()) { return None; }
        let p = crt_call!(wcrt_memory(op, ptr::null_mut(), src.as_ptr(), n, arg));
        (!p.is_null()).then(|| Memory(p))
    }
    pub(crate) fn copy(dst: &mut [u8], src: &[u8]) -> bool {
        if dst.len() < src.len() { return false; }
        crt_call!(wcrt_memory(5, dst.as_mut_ptr(), src.as_ptr(), src.len(), 0));
        true
    }
    pub(crate) fn fill(dst: &mut [u8], byte: u8) {
        crt_call!(wcrt_memory(6, dst.as_mut_ptr(), ptr::null(), dst.len(), byte as usize));
    }

    stack_callback!(compare_at[F: FnMut(usize, usize) -> i32](f: F, usize, a: usize, b: usize) -> i32 {
        f(a, b)
    });
    pub(crate) fn order<F: FnMut(usize, usize) -> i32>(search: u32, a: &mut [u8], width: usize, f: &mut F) -> usize {
        crt_call!(wcrt_order(search, a, width, ptr::from_mut(f) as usize, Some(compare_at::<F>)))
    }
    stack_callback!(save[F: FnMut(&[u8], &[u8]) -> bool](
        f: F, usize, path: *const u8, n: usize, data: *const u8, len: usize
    ) -> i32 {
        // SAFETY: The stream owns both spans until save returns. Empty data may be null.
        unsafe {
            let bytes = if len == 0 { &[] } else { slice::from_raw_parts(data, len) };
            f(slice::from_raw_parts(path, n), bytes) as i32
        }
    });
    pub(crate) fn flush<F: FnMut(&[u8], &[u8]) -> bool>(pid: u32, id: u64, close: u32, f: &mut F) -> u32 {
        crt_call!(wcrt_flush(pid, id, close, ptr::from_mut(f) as usize, Some(save::<F>)))
    }
    pub(crate) fn retire<F: FnMut(&[u8], &[u8]) -> bool>(pid: u32, f: &mut F) -> u32 {
        crt_call!(wcrt_retire(pid, ptr::from_mut(f) as usize, Some(save::<F>)))
    }
    stack_callback!(exchange[F: FnMut(&mut [u8]) -> i32](f: F, usize, data: *mut u8, n: usize) -> i32 {
        // SAFETY: DerpL lends an initialized, exclusive staging buffer to this callback.
        f(if n == 0 { &mut [] } else { unsafe { slice::from_raw_parts_mut(data, n) } })
    });
    pub(crate) fn buffers<F: FnMut(&mut [u8]) -> i32>(receive: u32, parts: &mut [Slot<'_>], f: &mut F) -> Reply {
        crt_call!(wcrt_buffers(receive, Slot::raw(parts), ptr::from_mut(f) as usize, Some(exchange::<F>)))
    }
    stack_callback!(invoke[F: FnMut(u64) -> i32](f: F, usize, entry: u64) -> i32 { f(entry) });
    pub(crate) fn callbacks<F: FnMut(u64) -> i32>(pid: u32, op: u32, key: u64, entries: &[u64], f: &mut F) -> Reply {
        crt_call!(wcrt_callbacks(pid, op, key, entries, ptr::from_mut(f) as usize, Some(invoke::<F>)))
    }

    #[test]
    fn slots_and_buffers() {
        let mut bytes = [0; 8];
        let mut text = *b"hi";
        assert_eq!(format(0, b"%s%d", &mut [Slot::buffer(0, &mut text), Slot::scalar(7)], &mut bytes).value, 3);
        assert_eq!(&bytes[..4], b"hi7\0");
        assert_eq!(scan(b"42", b"%d", &mut [Slot::buffer(0, &mut bytes[..3])]).error, 34);
        assert_eq!(scan(b"42", b"%d", &mut [Slot::buffer(0, &mut bytes)]).value, 1);
        assert_eq!(&bytes[..4], &42i32.to_le_bytes());
        let r = buffers(1, &mut [Slot::buffer(0, &mut text), Slot::buffer(0, &mut bytes)], &mut |buf| {
            buf[..3].copy_from_slice(b"abc");
            3
        });
        assert_eq!((r.extra, text, bytes[0]), (3, *b"ab", b'c'));
        assert!(memory(7, &text, 3, 0).is_none());
        assert!(memory(7, &text, 2, 0).unwrap().resize(16));
        fill(&mut bytes, 1);
        assert!(copy(&mut bytes, &text));
        assert_eq!(&bytes[..3], b"ab\x01");
        assert_eq!(order(1, &mut bytes, 1, &mut |_, _| 0), 4);
    }

    #[test]
    fn stream_and_initializer_callbacks() {
        let pid = 123;
        let file = open(pid, b"a", b"w", 0, 0, &[]);
        assert_eq!(file.error, 0);
        assert_eq!(io(pid, file.value, 1, 0, 0, b"data", &mut []).error, 0);
        let mut saved = false;
        assert_eq!(flush(pid, file.value, 1, &mut |p, b| { saved = p == b"a" && b == b"data"; saved }), 0);
        assert!(saved);
        assert_eq!(callbacks(pid, 1, 0, &[0, 7], &mut |v| v as i32).value, 7);
        assert_eq!(retire(pid, &mut |_, _| false), 0);
    }
}

#[allow(dead_code)]
pub(crate) mod win64_dwrite {
    mod ffi {
        include!(concat!(env!("OUT_DIR"), "/win64_dwrite_ffi.rs"));
    }

    #[allow(unused)]
    pub(crate) use ffi::{
        Life, Format, Settings, Property, Count, Metrics, LineMetrics, Cluster, Hit, Location,
        DrawSize, Run, Matrix, Bitmap, Rect, Paint, Origin, Shape, Sample, Params, Feature, Mapping,
        Selection, FontInfo, Fragment, Design, Registration, CustomFile, RefPlan,
        wdw_retire as retire, wdw_reset as reset, wdw_life as life, wdw_query as query,
        wdw_addref as addref, wdw_release as release, wdw_set_settings as set_settings,
        wdw_hit_point as hit_point, wdw_hit_position as hit_position,
        wdw_create_bitmap as create_bitmap, wdw_resize as resize, wdw_set_ppd as set_ppd,
        wdw_raster_size as raster_size, wdw_recommended_mode as recommended_mode,
        wdw_create_typography as create_typography, wdw_add_feature as add_feature,
        wdw_guest_face as guest_face, wdw_table as table, wdw_fragment as fragment,
        wdw_registration as registration, wdw_custom_file as custom_file,
        wdw_get_custom_file as get_custom_file, wdw_alpha_bounds as alpha_bounds,
        wdw_create_font_set as create_font_set, wdw_font_set as font_set,
        wdw_font_from_face as font_from_face, wdw_has_character as has_character,
        wdw_glyph_count as glyph_count, wdw_bind_family as bind_family,
        wdw_family_source as family_source, wdw_layout_request as layout_request,
        wdw_stream_size as stream_size, wdw_reference_from_file as reference_from_file,
        wdw_iid as iid, wdw_check_iid as check_iid, wdw_number_substitution as number_substitution,
    };

    macro_rules! constants {
        ($ty:ty, $($name:ident = $value:expr),+ $(,)?) => {
            $(pub(crate) const $name: $ty = $value;)+
        };
    }
    constants! { i32,
        OK = 0, FAIL = -2147467259, INVALID = -2147024809, SHORT = -2147024774,
        NO_INTERFACE = -2147467262, NOT_IMPL = -2147467263, NO_FONT = -2003283966,
        FILE_FORMAT = 0x88985000u32 as i32,
    }
    constants! { u32,
        FORMAT = 1, LAYOUT = 2, BITMAP = 3, PARAMS = 4, TYPOGRAPHY = 5, STRINGS = 6, FILE = 7,
        ANALYSIS = 8, COLLECTION = 30, FAMILY = 31, WEIGHT = 32, STYLE = 33, STRETCH = 34, SIZE = 35,
        UNDERLINE = 36, STRIKE = 37, EFFECT = 38, INLINE_OBJECT = 39, STYLE_TYPOGRAPHY = 40,
        LOCALE = 41,
    }

    fn wide(text: &[u16]) -> ffi::Wide {
        ffi::Wide { ptr: text.as_ptr(), len: text.len() }
    }

    fn optional<T>(value: Option<&T>) -> *const T {
        value.map_or(core::ptr::null(), core::ptr::from_ref)
    }

    fn destination<T>(out: Option<&mut [T]>) -> (*mut T, usize) {
        out.map_or((core::ptr::null_mut(), 0), |s| (s.as_mut_ptr(), s.len()))
    }

    macro_rules! dwrite_call {
        ($call:ident($($arg:expr),* $(,)?)) => {
            // SAFETY: Inputs remain live and outputs exclusive for this call. All counts
            // are bounded by the associated slices. No host pointers are retained.
            unsafe { ffi::$call($($arg),*) }
        };
    }

    #[derive(Default)]
    pub(crate) struct DrawBuffers<'a> {
        pub runs: &'a mut [Run],
        pub ids: &'a mut [u16],
        pub advances: &'a mut [f32],
        pub map: &'a mut [u16],
        pub strings: &'a mut [u16],
    }

    pub(crate) struct Filter<'a> {
        pub property: u32,
        pub value: &'a [u16],
    }

    // A slice passed as a pointer and a count always supplies its own length.
    macro_rules! dwrite_calls {
        ($($name:ident($($arg:ident: $ty:ty $(=> $convert:path)? $(as ($ptr:ident, len))?),*)
            -> $ret:ty = $call:ident;)+) => {
            $(
                pub(crate) fn $name($($arg: $ty),*) -> $ret {
                    $($(let $arg = $convert($arg);)?)*
                    dwrite_call!($call($($arg $(.$ptr(), $arg.len())?),*))
                }
            )+
        };
    }

    dwrite_calls! {
        create_format(pid: u32, id: u64, f: Format, family: &[u16] => wide, locale: &[u16] => wide) -> i32
            = wdw_create_format;
        create_layout(
            pid: u32, id: u64, fmt: u64, units: &[u16] => wide, width: f32, height: f32, dpi: f32,
            m11: f32, mode: u32
        ) -> i32 = wdw_create_layout;
        get_settings(pid: u32, id: u64, dest: &mut Settings) -> i32 = wdw_get_settings;
        set_range(
            pid: u32, id: u64, revision: u64, start: u32, length: u32, key: u32, value: u64,
            text: &[u16] => wide
        ) -> i32 = wdw_set_range;
        references(pid: u32, id: u64, revision: u64, effects: bool, dest: &mut [u64] as (as_mut_ptr, len)) -> Count
            = wdw_references;
        text_metrics(pid: u32, id: u64, dest: &mut Metrics) -> i32 = wdw_text_metrics;
        min_width(pid: u32, id: u64, dest: &mut f32) -> i32 = wdw_min_width;
        line_metrics(pid: u32, id: u64, dest: &mut [LineMetrics] as (as_mut_ptr, len)) -> Count = wdw_line_metrics;
        clusters(pid: u32, id: u64, dest: &mut [Cluster] as (as_mut_ptr, len)) -> Count = wdw_clusters;
        hit_range(
            pid: u32, id: u64, pos: u32, length: u32, ox: f32, oy: f32,
            dest: &mut [Hit] as (as_mut_ptr, len)
        ) -> Count = wdw_hit_range;
        get_bitmap(pid: u32, id: u64, dest: &mut Bitmap) -> i32 = wdw_get_bitmap;
        set_transform(pid: u32, id: u64, matrix: Option<&Matrix> => optional) -> i32 = wdw_set_transform;
        sync_pixels(pid: u32, id: u64, src: &[u32] as (as_ptr, len)) -> i32 = wdw_sync_pixels;
        pixels(pid: u32, id: u64, dest: &mut [u32] as (as_mut_ptr, len)) -> Count = wdw_pixels;
        draw_glyphs(
            pid: u32, id: u64, revision: u64, run: Origin, samples: &[Sample] as (as_ptr, len),
            mask: &[u8] as (as_ptr, len)
        ) -> Paint = wdw_draw_glyphs;
        create_params(pid: u32, id: u64, custom: Option<&Params> => optional) -> i32 = wdw_create_params;
        params(pid: u32, id: u64, dest: &mut Params) -> i32 = wdw_params;
        feature(pid: u32, id: u64, index: usize, dest: &mut Feature) -> Count = wdw_feature;
        add_file(
            pid: u32, data: &[u8] as (as_ptr, len), guest: u64, key: u64, path: &[u16] => wide,
            resource: &[u16] => wide, map: &[Mapping] as (as_ptr, len),
            glyphs: &[Shape] as (as_ptr, len)
        ) -> Count = wdw_add_file;
        add_alias(pid: u32, file: usize, name: &[u16] => wide) -> Count = wdw_add_alias;
        create_collection(pid: u32, id: u64, faces: &[usize] as (as_ptr, len)) -> i32 = wdw_create_collection;
        families(pid: u32, collection: u64, name: &[u16] => wide, nth: usize, first: usize) -> Selection
            = wdw_families;
        match_font(
            pid: u32, collection: u64, family: &[u16] => wide, weight: u32, style: u32, stretch: u32,
            first: usize
        ) -> Count = wdw_match_font;
        map_characters(pid: u32, text: &[u16] => wide, family: &[u16] => wide, weight: u32, style: u32) -> Selection
            = wdw_map_characters;
        find_path(pid: u32, path: &[u16] => wide, fallback: usize, resource: bool, last: bool) -> usize
            = wdw_find_path;
        font_info(pid: u32, face: usize, dest: &mut FontInfo) -> Count = wdw_font_info;
        font_name(pid: u32, face: usize, info: u32, dest: &mut [u16] as (as_mut_ptr, len)) -> Count = wdw_font_name;
        create_strings(pid: u32, id: u64, text: &[u16] => wide) -> i32 = wdw_create_strings;
        localized(pid: u32, id: u64, locale: bool, dest: &mut [u16] as (as_mut_ptr, len)) -> Count = wdw_localized;
        create_analysis(
            pid: u32, id: u64, run: Origin, ppd: f32, xf: Matrix, mode: u32, aa: u32,
            samples: &[Sample] as (as_ptr, len), mask: &[u8] as (as_ptr, len)
        ) -> i32 = wdw_create_analysis;
        match_set(pid: u32, id: u64, source: u64, family: &[u16] => wide, weight: u32, style: u32) -> i32
            = wdw_match_set;
        alias_indices(pid: u32, file: usize, dest: &mut [usize] as (as_mut_ptr, len)) -> Count = wdw_alias_indices;
        plan_references(
            pid: u32, id: u64, key: u32, start: u32, length: u32, value: u64,
            dest: &mut [u64] as (as_mut_ptr, len)
        ) -> RefPlan = wdw_plan_references;
        reference_from_path(pid: u32, path: &[u16] => wide, index: u32, simulations: u32) -> Count
            = wdw_reference_from_path;
        read_font(data: &[u8] as (as_ptr, len), dest: &mut FontInfo) -> i32 = wdw_read_font;
        match_stream(pid: u32, data: &[u8] as (as_ptr, len)) -> Count = wdw_match_stream;
    }

    pub(crate) fn overhang(dest: &mut [f32; 4]) -> i32 {
        dwrite_call!(wdw_overhang(dest.as_mut_ptr()))
    }

    pub(crate) fn get_range(
        pid: u32, id: u64, pos: u32, key: u32, base: bool, dest: Option<&mut [u16]>,
    ) -> Property {
        let (ptr, cap) = destination(dest);
        dwrite_call!(wdw_get_range(pid, id, pos, key, base, ptr, cap))
    }

    pub(crate) fn draw(
        pid: u32, id: u64, revision: u64, ox: f32, oy: f32, buffers: DrawBuffers<'_>,
    ) -> DrawSize {
        let raw = ffi::DrawBuffers {
            runs: buffers.runs.as_mut_ptr(),
            run_count: buffers.runs.len(),
            ids: buffers.ids.as_mut_ptr(),
            advances: buffers.advances.as_mut_ptr(),
            glyph_count: buffers.ids.len().min(buffers.advances.len()),
            map: buffers.map.as_mut_ptr(),
            units: buffers.map.len(),
            strings: buffers.strings.as_mut_ptr(),
            string_count: buffers.strings.len(),
        };
        dwrite_call!(wdw_draw(pid, id, revision, ox, oy, raw))
    }

    pub(crate) fn glyph_indices(pid: u32, face: usize, codes: &[u32], dest: &mut [u16]) -> i32 {
        if dest.len() < codes.len() {
            return INVALID;
        }
        dwrite_call!(wdw_glyph_indices(pid, face, codes.as_ptr(), dest.as_mut_ptr(), codes.len()))
    }

    pub(crate) fn glyph_advances(
        pid: u32, face: usize, em: f32, ids: &[u16], dest: &mut [f32],
    ) -> i32 {
        if dest.len() < ids.len() {
            return INVALID;
        }
        dwrite_call!(wdw_glyph_advances(pid, face, em, ids.as_ptr(), dest.as_mut_ptr(), ids.len()))
    }

    pub(crate) fn design_metrics(pid: u32, face: usize, ids: &[u16], dest: &mut [Design]) -> i32 {
        if dest.len() < ids.len() {
            return INVALID;
        }
        dwrite_call!(wdw_design_metrics(pid, face, ids.as_ptr(), dest.as_mut_ptr(), ids.len()))
    }

    pub(crate) fn alpha_texture(
        pid: u32, id: u64, kind: u32, rect: Rect, dest: Option<&mut [u8]>,
    ) -> i32 {
        let (ptr, cap) = destination(dest);
        dwrite_call!(wdw_alpha_texture(pid, id, kind, rect, ptr, cap))
    }

    pub(crate) fn filter_set(pid: u32, id: u64, source: u64, props: &[Filter<'_>]) -> i32 {
        let mut filters = [ffi::Filter { property: 0, value: wide(&[]) }; 64];
        if props.len() > filters.len() {
            return INVALID;
        }
        for (dst, src) in filters.iter_mut().zip(props) {
            *dst = ffi::Filter { property: src.property, value: wide(src.value) };
        }
        dwrite_call!(wdw_filter_set(pid, id, source, filters.as_ptr(), props.len()))
    }

    #[test]
    fn localized_text_and_capacity() {
        let text = [0x41, 0xd83d, 0xde00];
        assert_eq!(create_strings(1, 13, &text), OK);
        let mut out = [0xffff; 4];
        assert_eq!(localized(1, 13, false, &mut out[..3]).count, text.len());
        assert_eq!(out, [0xffff; 4]);
        assert_eq!(localized(1, 13, false, &mut out), Count { status: OK, count: text.len() });
        assert_eq!(out, [0x41, 0xd83d, 0xde00, 0]);
        assert_eq!(glyph_indices(1, 0, &[65], &mut []), INVALID);
        retire(1);
        assert_eq!(life(1, 13).status, INVALID);
        reset();
    }
}

#[cfg(test)]
mod bridge_tests {
    use super::{input_router as ir, linux_tmpfs as tmp, pci_bus as pci, win64_security as sec};

    #[test]
    fn pci_config_and_windows() {
        let mut command = 7;
        let status = pci::clear_bus_master(&mut |offset, width, value| {
            if offset != 4 || !matches!(width, 2 | 10) {
                return pci::PciReply { status: 7, value: 0 };
            }
            if width == 10 {
                command = value;
            }
            pci::PciReply { status: 0, value: command.into() }
        });
        assert_eq!((status, command), (0, 3));
        let base = 1u64 << 32;
        let windows = [pci::PciWindow { bus_start: base, length: 16384, translation: 0, kind: 0 }];
        let mut tested = alloc::vec::Vec::new();
        let addr = pci::select_unassigned_mmio_bar(&windows, &[base], 4096, |a, _| {
            tested.push(a);
            a == base + 4096
        }).unwrap();
        assert_eq!(tested, [base + 4096, base + 8192]);
        assert_eq!(addr, base + 8192);
        let bar = pci::PciSizedBar { bus: addr, bytes: 4096 };
        assert_eq!(pci::translate(bar, &windows), pci::PciReply { status: 0, value: addr });
        assert_ne!(pci::translate(bar, &[]).status, 0);
    }

    #[test]
    fn pci_scan_visits_one_function() {
        let root = pci::PciRoot {
            segment: 0, base_bus: 0, count: 1, starts: [0; 256], ends: [0; 256],
        };
        let mut seen = None;
        let summary = pci::enumerate(
            &[root], pci::default_limits(),
            &mut |bdf, offset, _| {
                let value = match (bdf, offset) {
                    (0, 0) => 0x1041_1af4,
                    (_, 0) => 0xffff,
                    _ => 0,
                };
                pci::PciReply { value, status: 0 }
            },
            &mut |f| {
                seen = Some((f.vendor, f.device));
                pci::PciReply::default()
            },
        );
        assert_eq!((summary.error, summary.functions), (0, 1));
        assert_eq!(seen, Some((0x1af4, 0x1041)));
        let candidates = [pci::PciCandidate { bdf: 8, bar_count: 6, ..Default::default() }];
        let inventory = pci::Inventory { candidates: &candidates, belongs: true, segment: 0, base_bus: 0 };
        let choice = pci::select_device(inventory, 0, 0, None, 0);
        assert_eq!((choice.status, choice.bdf), (0, 8));
    }

    #[test]
    fn motion_batches_end_at_device_boundary() {
        let mut range = ir::RouterRange::default();
        let mut batches = ir::RouterBatches::default();
        ir::scan(&mut range, ir::RELATIVE);
        assert!(!ir::batch(&mut batches, range, true, 7));
        assert!(ir::batch(&mut batches, range, true, 3));
        ir::device_boundary(&mut batches);
        assert!(!ir::batch(&mut batches, range, false, 0));
        assert_eq!(batches.oldest, 3);
    }

    #[test]
    fn sid_and_acl_buffers() {
        let sid = sec::collect_bytes(|out| sec::parse_sid(b"WD", out)).unwrap();
        assert!(sec::valid_sid(&sid));
        let mut short = [0xaa; 2];
        let r = sec::parse_sid(b"WD", &mut short);
        assert_eq!((r.error, r.value, short), (122, sid.len() as u64, [0xaa; 2]));
        let change = sec::Change { mask: 1, mode: 1, principal: &sid, ..Default::default() };
        let acl = sec::collect_bytes(|out| sec::merge_acl(None, &[change], out)).unwrap();
        assert_eq!(sec::entries(&acl), sec::WsecResult { value: 1, error: 0 });
        assert_eq!(sec::merge_acl(Some(&[]), &[change], &mut []).error, 1336);
    }

    #[test]
    fn tmpfs_external_target_and_capacity() {
        assert_eq!(tmp::strip_tmpfs_prefix("/var/tmp/dir///"), Ok("dir"));
        assert_eq!(tmp::strip_tmpfs_prefix("/tmpx/dir"), Err(-18));
        tmp::reset();
        let link = tmp::symlink(b"/etc/dir", "link", 0, 0, tmp::TmpfsTime::default(), &mut []);
        assert_eq!(link.result.error, 0);
        let short = tmp::access("link/f", &mut []);
        assert_eq!((short.result, short.len, short.external), (-34, 10, true));
        let mut buf = [0; 10];
        let full = tmp::access("link/f", &mut buf);
        assert_eq!((full.result, full.len, full.external), (-18, 10, true));
        assert_eq!(&buf, b"/etc/dir/f");
        tmp::shutdown();
    }
}
