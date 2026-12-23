// SPDX-License-Identifier: GPL-2.0
//! Multi-head atomic KMS with dynamic mode switching, DPMS and hotplug.
//! Up to 4 simultaneous heads (CRTC + primary plane) and up to 8 connectors.
//! The display engine owns scanout memory; GEM shmem buffers are mapped only
//! while copying a frame.

use core::{mem::size_of, ptr};
use kernel::{bindings as b, error::to_result, prelude::*, sync::Arc};
use nova_core::api::{KmsConnector, KmsHeadConfig, KmsTiming, VramLease};

const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
const XRGB2101010: u32 = u32::from_le_bytes(*b"XR30");
const ARGB2101010: u32 = u32::from_le_bytes(*b"AR30");
const XBGR2101010: u32 = u32::from_le_bytes(*b"XB30");
const ABGR2101010: u32 = u32::from_le_bytes(*b"AB30");
const MAX_HEADS: usize = 4;
const MAX_CONNECTORS: usize = 8;
const MAX_SCANOUT_BYTES: u64 = 16 << 20;

static FORMATS: [u32; 6] = [
    XRGB8888,
    ARGB8888,
    XRGB2101010,
    ARGB2101010,
    XBGR2101010,
    ABGR2101010,
];
static CURSOR_FORMATS: [u32; 1] = [ARGB8888];

const fn fourcc_to_format(fourcc: u32) -> u8 {
    match fourcc {
        XRGB2101010 | ARGB2101010 => 1,
        XBGR2101010 | ABGR2101010 => 2,
        _ => 0,
    }
}

// GA106 generic uncompressed kind 6, Turing sector layout, GOB height
// generation 2. Lower nibble is log2 of the block height in 8-row GOBs.
const TILED: u64 = 0x0300_0000_0060_6010;
static MODIFIERS: [u64; 8] = [
    0,
    TILED,
    TILED | 1,
    TILED | 2,
    TILED | 3,
    TILED | 4,
    TILED | 5,
    0x00ff_ffff_ffff_ffff, // DRM_FORMAT_MOD_INVALID
];

const fn surface_len(
    width: u32,
    height: u32,
    pitch: u32,
    offset: u32,
    size: usize,
    modifier: u64,
) -> Option<usize> {
    let Some(linear) = frame_len(width, height, pitch, offset, size) else {
        return None;
    };
    if modifier == 0 {
        return Some(linear);
    }
    if modifier < TILED || modifier > TILED + 5 || pitch % 64 != 0 || offset % 512 != 0 {
        return None;
    }
    let rows = 8u64 << (modifier - TILED);
    let aligned = (height as u64 + rows - 1) & !(rows - 1);
    let Some(bytes) = aligned.checked_mul(pitch as u64) else {
        return None;
    };
    if bytes > isize::MAX as u64 || bytes + offset as u64 > size as u64 {
        return None;
    }
    Some(bytes as usize)
}

// COPY2 reads from the start of the pinned allocation. The whole last block
// must fit both the GEM object (surface_len) and its physical backing.
const fn local_log(modifier: u64, offset: u32, len: usize, bytes: u64) -> Option<u8> {
    if offset != 0 || modifier < TILED || modifier > TILED + 5 || len as u64 > bytes {
        return None;
    }
    Some((modifier - TILED) as u8)
}

const _: () = {
    assert!(matches!(
        surface_len(16, 9, 64, 0, 1024, TILED | 1),
        Some(1024)
    ));
    assert!(surface_len(16, 9, 64, 0, 1023, TILED | 1).is_none());
    assert!(surface_len(16, 9, 64, 0, 1024, TILED | 6).is_none());
    assert!(surface_len(16, 9, 64, 4, 2048, TILED).is_none());
    assert!(surface_len(16, 9, 68, 0, 2048, TILED).is_none());
    assert!(matches!(
        surface_len(1920, 1280, 7680, 0, 9_830_400, TILED | 4),
        Some(9_830_400)
    ));
    assert!(matches!(
        local_log(TILED | 4, 0, 9_830_400, 9_830_400),
        Some(4)
    ));
    assert!(matches!(local_log(TILED, 0, 512, 512), Some(0)));
    assert!(matches!(local_log(TILED | 5, 0, 16384, 16384), Some(5)));
    assert!(local_log(TILED | 4, 0, 9_830_400, 9_830_399).is_none());
    assert!(local_log(TILED, 512, 512, 1024).is_none());
    assert!(local_log(0, 0, 512, 512).is_none());
    assert!(local_log(TILED | 6, 0, 512, 512).is_none());
};

fn mode_to_timing(m: &b::drm_display_mode) -> Option<KmsTiming> {
    let reject = b::DRM_MODE_FLAG_INTERLACE | b::DRM_MODE_FLAG_DBLSCAN | b::DRM_MODE_FLAG_DBLCLK;
    if m.clock <= 0 || (m.flags & reject) != 0 {
        return None;
    }
    let pixel_hz = (m.clock as u32).checked_mul(1000)?;
    let width = u32::from(m.hdisplay);
    let height = u32::from(m.vdisplay);
    let hsync_start = u32::from(m.hsync_start);
    let hsync_end = u32::from(m.hsync_end);
    let htotal = u32::from(m.htotal);
    let vsync_start = u32::from(m.vsync_start);
    let vsync_end = u32::from(m.vsync_end);
    let vtotal = u32::from(m.vtotal);
    if !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || !(width < hsync_start && hsync_start < hsync_end && hsync_end < htotal && htotal < (1 << 15))
        || !(height < vsync_start && vsync_start < vsync_end && vsync_end < vtotal && vtotal < (1 << 15))
        || pixel_hz >= (1 << 31)
    {
        return None;
    }
    let pitch = (width * 4).next_multiple_of(64);
    if u64::from(pitch) * u64::from(height) > MAX_SCANOUT_BYTES {
        return None;
    }
    Some(KmsTiming {
        width,
        height,
        pixel_hz,
        htotal,
        vtotal,
        hsync_start,
        hsync_end,
        vsync_start,
        vsync_end,
        hsync_positive: (m.flags & b::DRM_MODE_FLAG_PHSYNC) != 0,
        vsync_positive: (m.flags & b::DRM_MODE_FLAG_PVSYNC) != 0,
        bpc10: false,
        vrr_enabled: false,
        hdr_metadata: None,
    })
}

enum Source {
    Local(Arc<VramLease>, Option<u8>),
    Shadow(usize),
}

/// # Safety
/// The plane state must hold a live framebuffer created by this device.
unsafe fn source(fb: *mut b::drm_framebuffer) -> Result<Source> {
    // SAFETY: The framebuffer owns its plane's GEM reference. Geometry and
    // the object's backing are immutable for the life of that reference.
    unsafe {
        let obj = (*fb).obj[0];
        if obj.is_null() {
            return Err(EINVAL);
        }
        let len = surface_len(
            (*fb).width,
            (*fb).height,
            (*fb).pitches[0],
            (*fb).offsets[0],
            (*obj).size,
            (*fb).modifier,
        )
        .ok_or(EINVAL)?;
        if let Some(pin) = super::rm::scanout_pin(obj) {
            if let Some(log) = local_log((*fb).modifier, (*fb).offsets[0], len, pin.size()) {
                Ok(Source::Local(pin, Some(log)))
            } else if (*fb).modifier == 0 && (*fb).offsets[0] == 0 && len as u64 <= pin.size() {
                Ok(Source::Local(pin, None))
            } else {
                Err(EINVAL)
            }
        } else {
            Ok(Source::Shadow(len))
        }
    }
}

#[repr(C)]
struct HeadSlot {
    crtc: b::drm_crtc,
    primary: b::drm_plane,
    cursor: b::drm_plane,
    head_index: u32,
    cursor_fb_id: u32,
    state: *mut KmsState,
}

#[repr(C)]
struct ConnectorSlot {
    connector: b::drm_connector,
    encoder: b::drm_encoder,
    display_id: u32,
    max_pixel_hz: u32,
    is_dp: bool,
    connected: bool,
    state: *mut KmsState,
}

// Allocated before drmm_mode_config_init, hence still alive when the DRM
// managed cleanup action invokes the KMS objects' destroy callbacks.
#[repr(C)]
pub(crate) struct KmsState {
    num_heads: u32,
    num_connectors: u32,
    last_reprobe_ns: core::sync::atomic::AtomicU64,
    heads: [HeadSlot; MAX_HEADS],
    connectors: [ConnectorSlot; MAX_CONNECTORS],
}

/// # Safety
/// `state` must be a valid `KmsState` owned by `dev` and serialized by DRM modeset locks.
unsafe fn apply_connectors(state: *mut KmsState, fresh: &[KmsConnector]) {
    // SAFETY: Caller holds DRM modeset locks (or is in single-threaded init) and `state` is valid.
    unsafe {
        let count = (*state).num_connectors as usize;
        for i in 0..count {
            let slot = &raw mut (*state).connectors[i];
            let id = (*slot).display_id;
            let conn = &raw mut (*slot).connector;
            if let Some(info) = fresh.iter().find(|c| c.display_id == id) {
                (*slot).connected = info.connected;
                (*slot).max_pixel_hz = info.max_pixel_hz;
                (*conn).status = if info.connected {
                    b::drm_connector_status_connector_status_connected
                } else {
                    b::drm_connector_status_connector_status_disconnected
                };
                if info.connected && !info.edid.is_empty() {
                    let blob = b::drm_edid_alloc(info.edid.as_ptr().cast(), info.edid.len());
                    if !blob.is_null() {
                        if b::drm_edid_valid(blob) {
                            let _ = b::drm_edid_connector_update(conn, blob);
                        } else {
                            let _ = b::drm_edid_connector_update(conn, ptr::null());
                        }
                        b::drm_edid_free(blob);
                    }
                } else {
                    let _ = b::drm_edid_connector_update(conn, ptr::null());
                }
                let range = (*conn).display_info.monitor_range;
                let vrr_capable = info.connected
                    && range.max_vfreq > range.min_vfreq
                    && range.min_vfreq > 0;
                b::drm_connector_set_vrr_capable_property(conn, vrr_capable);
            } else {
                (*slot).connected = false;
                let _ = b::drm_edid_connector_update(conn, ptr::null());
                b::drm_connector_set_vrr_capable_property(conn, false);
            }
        }
    }
}

unsafe extern "C" fn detect(
    connector: *mut b::drm_connector,
    force: bool,
) -> b::drm_connector_status {
    // SAFETY: Callback installed exclusively on ConnectorSlot::connector.
    unsafe {
        let slot = kernel::container_of!(connector, ConnectorSlot, connector);
        if force {
            let kms = (*slot).state;
            let now = b::ktime_get_mono_fast_ns();
            let prev = (*kms)
                .last_reprobe_ns
                .load(core::sync::atomic::Ordering::Relaxed);
            if now.saturating_sub(prev) >= 500_000_000 {
                if let Ok(fresh) = super::kms_reprobe((*connector).dev) {
                    apply_connectors(kms, &fresh);
                    (*kms)
                        .last_reprobe_ns
                        .store(b::ktime_get_mono_fast_ns(), core::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        if (*slot).connected {
            b::drm_connector_status_connector_status_connected
        } else {
            b::drm_connector_status_connector_status_disconnected
        }
    }
}

unsafe extern "C" fn get_modes(connector: *mut b::drm_connector) -> i32 {
    // SAFETY: `connector` has its EDID updated by init/detect via drm_edid_connector_update.
    unsafe { b::drm_edid_connector_add_modes(connector) }
}

unsafe extern "C" fn connector_mode_valid(
    connector: *mut b::drm_connector,
    mode: *const b::drm_display_mode,
) -> b::drm_mode_status {
    // SAFETY: DRM passes a valid ConnectorSlot::connector and display mode.
    unsafe {
        let slot = kernel::container_of!(connector, ConnectorSlot, connector);
        let Some(t) = mode_to_timing(&*mode) else {
            return b::drm_mode_status_MODE_BAD;
        };
        if t.pixel_hz > (*slot).max_pixel_hz {
            return b::drm_mode_status_MODE_BAD;
        }
        b::drm_mode_status_MODE_OK
    }
}

unsafe extern "C" fn crtc_mode_valid(
    _crtc: *mut b::drm_crtc,
    requested: *const b::drm_display_mode,
) -> b::drm_mode_status {
    // SAFETY: DRM supplies a live display mode.
    unsafe {
        if mode_to_timing(&*requested).is_some() {
            b::drm_mode_status_MODE_OK
        } else {
            b::drm_mode_status_MODE_BAD
        }
    }
}

unsafe extern "C" fn atomic_check(
    dev: *mut b::drm_device,
    state: *mut b::drm_atomic_commit,
) -> i32 {
    // SAFETY: DRM invokes atomic_check with modeset locks held and valid dev/state.
    unsafe {
        let ret = b::drm_atomic_helper_check(dev, state);
        if ret != 0 {
            return ret;
        }
        let kms = super::kms_state_ptr(dev);
        if kms.is_null() {
            return 0;
        }
        let num_crtcs = (*kms).num_heads as usize;
        let num_conns = (*kms).num_connectors as usize;
        // Trigger a head reprogram if VRR, max_bpc, or HDR output metadata changed.
        for c in 0..num_conns {
            let slot = &raw mut (*kms).connectors[c];
            let conn = &raw mut (*slot).connector;
            let idx = (*conn).index as usize;
            if idx >= (*state).num_connector as usize {
                continue;
            }
            let old_cs = (*(*state).connectors.add(idx)).old_state;
            let new_cs = (*(*state).connectors.add(idx)).new_state;
            if !old_cs.is_null() && !new_cs.is_null() && !(*new_cs).crtc.is_null() {
                let hdr_changed = !b::drm_connector_atomic_hdr_metadata_equal(old_cs, new_cs);
                let bpc_changed = (*old_cs).max_requested_bpc != (*new_cs).max_requested_bpc;
                if hdr_changed || bpc_changed {
                    let ci = (*(*new_cs).crtc).index as usize;
                    let crtc_new = (*(*state).crtcs.add(ci)).new_state;
                    if !crtc_new.is_null() {
                        (*crtc_new).set_mode_changed(true);
                    }
                }
            }
        }
        let mut needs_imp = false;
        for i in 0..num_crtcs {
            let old_cs = (*(*state).crtcs.add(i)).old_state;
            let cs = (*(*state).crtcs.add(i)).new_state;
            if !old_cs.is_null() && !cs.is_null() && (*old_cs).vrr_enabled != (*cs).vrr_enabled {
                (*cs).set_mode_changed(true);
            }
            if !cs.is_null() && ((*cs).mode_changed() || (*cs).active_changed() || (*cs).connectors_changed()) {
                needs_imp = true;
                break;
            }
        }
        if !needs_imp {
            return 0;
        }
        let mut configs = [KmsHeadConfig {
            head: 0,
            display_id: 0,
            timing: KmsTiming {
                width: 0,
                height: 0,
                pixel_hz: 0,
                htotal: 0,
                vtotal: 0,
                hsync_start: 0,
                hsync_end: 0,
                vsync_start: 0,
                vsync_end: 0,
                hsync_positive: false,
                vsync_positive: false,
                bpc10: false,
                vrr_enabled: false,
                hdr_metadata: None,
            },
        }; MAX_HEADS];
        let mut count = 0usize;
        for h in 0..num_crtcs {
            let crtc = &raw mut (*kms).heads[h].crtc;
            let new_cs = (*(*state).crtcs.add((*crtc).index as usize)).new_state;
            let cs = if !new_cs.is_null() { new_cs } else { (*crtc).state };
            if cs.is_null() || !(*cs).enable || !(*cs).active {
                continue;
            }
            let Some(timing) = mode_to_timing(&(*cs).adjusted_mode) else {
                return EINVAL.to_errno();
            };
            // Find the connector attached to this CRTC in the proposed state.
            let mut display_id = 0u32;
            for c in 0..num_conns {
                let slot = &raw mut (*kms).connectors[c];
                let conn = &raw mut (*slot).connector;
                let idx = (*conn).index as usize;
                let conn_state = if idx < (*state).num_connector as usize {
                    let ns = (*(*state).connectors.add(idx)).new_state;
                    if !ns.is_null() { ns } else { (*conn).state }
                } else {
                    (*conn).state
                };
                if !conn_state.is_null() && (*conn_state).crtc == crtc {
                    display_id = (*slot).display_id;
                    break;
                }
            }
            if display_id == 0 {
                return EINVAL.to_errno();
            }
            configs[count] = KmsHeadConfig {
                head: h as u32,
                display_id,
                timing,
            };
            count += 1;
        }
        if count > 0 {
            if let Err(err) = super::kms_check_imp(dev, &configs[..count]) {
                return err.to_errno();
            }
        }
        0
    }
}

unsafe extern "C" fn check_crtc(crtc: *mut b::drm_crtc, commit: *mut b::drm_atomic_commit) -> i32 {
    // SAFETY: Called under the modeset lock for a CRTC in this commit.
    unsafe {
        let state = (*(*commit).crtcs.add((*crtc).index as usize)).new_state;
        if (*state).enable {
            b::drm_atomic_helper_check_crtc_primary_plane(state)
        } else {
            0
        }
    }
}

unsafe extern "C" fn check_plane(
    plane: *mut b::drm_plane,
    commit: *mut b::drm_atomic_commit,
) -> i32 {
    // SAFETY: DRM locks and includes this plane and its attached CRTC in the
    // transaction. The new state must be used even on TEST_ONLY commits.
    unsafe {
        let state = (*(*commit).planes.add((*plane).index as usize)).new_state;
        let crtc = (*state).crtc;
        let target = if crtc.is_null() {
            ptr::null_mut()
        } else {
            (*(*commit).crtcs.add((*crtc).index as usize)).new_state
        };
        let scale = b::DRM_PLANE_NO_SCALING as i32;
        let ret = b::drm_atomic_helper_check_plane_state(state, target, scale, scale, false, false);
        let fb = (*state).fb;
        if ret != 0 || fb.is_null() {
            return ret;
        }
        let mode_mismatch = !target.is_null()
            && ((*fb).width != u32::from((*target).adjusted_mode.hdisplay)
                || (*fb).height != u32::from((*target).adjusted_mode.vdisplay));
        if !(*state).visible
            || mode_mismatch
            || (*state).src_x != 0
            || (*state).src_y != 0
            || (*state).crtc_x != 0
            || (*state).crtc_y != 0
            || (*state).src_w != (*fb).width << 16
            || (*state).src_h != (*fb).height << 16
            || (*state).crtc_w != (*fb).width
            || (*state).crtc_h != (*fb).height
            || (*state).rotation != b::DRM_MODE_ROTATE_0
            || source(fb).is_err()
        {
            return EINVAL.to_errno();
        }
        0
    }
}

// The final row may end exactly at the end of the GEM allocation. Padding
// beyond its last pixel is not necessarily mapped.
pub(super) const fn frame_len(
    width: u32,
    height: u32,
    pitch: u32,
    offset: u32,
    size: usize,
) -> Option<usize> {
    let row = width as u64 * 4;
    if row == 0 || height == 0 || (pitch as u64) < row || (pitch | offset) & 3 != 0 {
        return None;
    }
    let len = (height - 1) as u64 * pitch as u64 + row;
    if len > isize::MAX as u64 || len + offset as u64 > size as u64 {
        return None;
    }
    Some(len as usize)
}

const _: () = {
    assert!(matches!(
        frame_len(1920, 1280, 7680, 0, 9_830_400),
        Some(9_830_400)
    ));
    assert!(matches!(frame_len(3, 2, 16, 4, 32), Some(28)));
    assert!(frame_len(3, 2, 16, 4, 31).is_none());
    assert!(frame_len(3, 2, 16, 2, 32).is_none());
    assert!(frame_len(3, 2, 14, 0, 32).is_none());
    assert!(frame_len(4, 1, 12, 0, 16).is_none());
    assert!(frame_len(4, 0, 16, 0, 16).is_none());
    assert!(frame_len(u32::MAX, 1, 16, 0, 16).is_none());
    assert!(frame_len(1, u32::MAX, u32::MAX - 3, 0, usize::MAX).is_none());
};

unsafe extern "C" fn begin_access(plane: *mut b::drm_plane, state: *mut b::drm_plane_state) -> i32 {
    // SAFETY: DRM owns the new shadow state and its framebuffer through end_access.
    unsafe {
        let fb = (*state).fb;
        if fb.is_null() {
            return 0;
        }
        match source(fb) {
            Ok(Source::Local(..)) => 0,
            Ok(Source::Shadow(_)) => b::drm_gem_begin_shadow_fb_access(plane, state),
            Err(err) => err.to_errno(),
        }
    }
}

unsafe extern "C" fn end_access(plane: *mut b::drm_plane, state: *mut b::drm_plane_state) {
    // SAFETY: DRM pairs this with a successful begin_access on the same state.
    unsafe {
        let fb = (*state).fb;
        if !fb.is_null() && matches!(source(fb), Ok(Source::Shadow(_))) {
            b::drm_gem_end_shadow_fb_access(plane, state);
        }
    }
}

unsafe extern "C" fn enable_crtc(crtc: *mut b::drm_crtc, state: *mut b::drm_atomic_commit) {
    // SAFETY: DRM has swapped states and invokes atomic_enable on a live CRTC embedded in HeadSlot.
    unsafe {
        let slot = kernel::container_of!(crtc, HeadSlot, crtc);
        let kms = (*slot).state;
        let head = (*slot).head_index;
        let cs = (*crtc).state;
        if cs.is_null() || !(*cs).active {
            return;
        }
        let Some(mut timing) = mode_to_timing(&(*cs).adjusted_mode) else {
            pr_err!("GA106 CRTC {} invalid adjusted_mode\n", head);
            return;
        };
        timing.vrr_enabled = (*cs).vrr_enabled;
        let mut display_id = 0u32;
        let mut eld_buf = [0u8; 128];
        let mut conn_max_bpc = 8u8;
        let mut conn_max_hz = 0u32;
        for i in 0..(*kms).num_connectors as usize {
            let cslot = &raw mut (*kms).connectors[i];
            let cstate = (*cslot).connector.state;
            if !cstate.is_null() && (*cstate).crtc == crtc {
                display_id = (*cslot).display_id;
                conn_max_hz = (*cslot).max_pixel_hz;
                conn_max_bpc = (*cstate).max_bpc;
                eld_buf.copy_from_slice(&(*cslot).connector.eld);
                let blob = (*cstate).hdr_output_metadata;
                if !blob.is_null() && (*blob).length >= 30 && !(*blob).data.is_null() {
                    let raw = core::slice::from_raw_parts((*blob).data.cast::<u8>(), 30);
                    let meta_type = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                    if meta_type == 0 {
                        let mut payload = [0u8; 26];
                        payload.copy_from_slice(&raw[4..30]);
                        timing.hdr_metadata = Some(payload);
                    }
                }
                break;
            }
        }
        if display_id == 0 {
            pr_err!("GA106 CRTC {} has no attached connector\n", head);
            return;
        }
        let p_idx = (*slot).primary.index as usize;
        let p_new = (*(*state).planes.add(p_idx)).new_state;
        let primary_10bit = !p_new.is_null()
            && !(*p_new).fb.is_null()
            && !(*(*p_new).fb).format.is_null()
            && fourcc_to_format((*(*(*p_new).fb).format).format) != 0;
        if conn_max_bpc >= 10
            && (timing.hdr_metadata.is_some() || primary_10bit)
            && u64::from(timing.pixel_hz) * 5 / 4 <= u64::from(conn_max_hz)
        {
            timing.bpc10 = true;
        }
        // If the primary plane is included in this commit with a live FB, plane.atomic_update
        // will immediately follow and upload frame 0 before routing. Otherwise (e.g. DPMS on
        // with unchanged FB), route immediately using the retained scanout buffer.
        let route_now = p_new.is_null() || (*p_new).fb.is_null();
        if let Err(err) =
            super::kms_enable_head((*crtc).dev, head, display_id, timing, &eld_buf, route_now)
        {
            pr_err!("GA106 CRTC {} enable failed {:?}\n", head, err);
        }
    }
}

unsafe extern "C" fn update(plane: *mut b::drm_plane, _commit: *mut b::drm_atomic_commit) {
    // SAFETY: Atomic helpers have swapped the states, waited for producer
    // fences and successfully run begin_access.
    unsafe {
        let state = (*plane).state;
        let fb = (*state).fb;
        let crtc = (*state).crtc;
        if fb.is_null() || crtc.is_null() || !(*(*crtc).state).active {
            return;
        }
        let head = (*crtc).index;
        let width = (*fb).width;
        let height = (*fb).height;
        let pitch = (*fb).pitches[0];
        let modifier = (*fb).modifier;
        let format = if !(*fb).format.is_null() {
            fourcc_to_format((*(*fb).format).format)
        } else {
            0
        };
        let len = match source(fb) {
            Ok(Source::Local(pin, log)) => {
                if let Err(err) = super::kms_local((*plane).dev, head, pin, pitch, width, height, log, format) {
                    pr_err!("GA106 local primary update head={} failed {:?}\n", head, err);
                }
                return;
            }
            Ok(Source::Shadow(len)) => len,
            Err(_) => {
                pr_err!("GA106 invalid primary GEM layout\n");
                return;
            }
        };
        let shadow = kernel::container_of!(state, b::drm_shadow_plane_state, base);
        let map = (*shadow).data[0];
        if map.is_iomem || map.__bindgen_anon_1.vaddr.is_null() {
            pr_err!("GA106 primary requires a CPU-mapped GEM buffer\n");
            return;
        }
        let data = map.__bindgen_anon_1.vaddr.cast::<u8>();
        if let Err(err) = super::kms_frame(
            (*plane).dev,
            head,
            data,
            len,
            pitch,
            width,
            height,
            modifier.checked_sub(TILED).map(|h| h as u8),
            format,
        ) {
            pr_err!("GA106 primary update head={} failed {:?}\n", head, err);
        }
    }
}

unsafe extern "C" fn disable(crtc: *mut b::drm_crtc, _commit: *mut b::drm_atomic_commit) {
    // SAFETY: The CRTC and its owning DRM device are live during the callback.
    unsafe {
        let slot = kernel::container_of!(crtc, HeadSlot, crtc);
        (*slot).cursor_fb_id = 0;
        let head = (*crtc).index;
        if let Err(err) = super::kms_blank((*crtc).dev, head) {
            pr_err!("GA106 CRTC {} disable failed {:?}\n", head, err);
        }
    }
}

unsafe extern "C" fn check_cursor(
    plane: *mut b::drm_plane,
    commit: *mut b::drm_atomic_commit,
) -> i32 {
    // SAFETY: DRM locks and includes this cursor plane and its CRTC in the atomic commit.
    unsafe {
        let state = (*(*commit).planes.add((*plane).index as usize)).new_state;
        let crtc = (*state).crtc;
        let target = if crtc.is_null() {
            ptr::null_mut()
        } else {
            (*(*commit).crtcs.add((*crtc).index as usize)).new_state
        };
        let scale = b::DRM_PLANE_NO_SCALING as i32;
        let ret = b::drm_atomic_helper_check_plane_state(state, target, scale, scale, true, true);
        let fb = (*state).fb;
        if ret != 0 || fb.is_null() {
            return ret;
        }
        if (*fb).width == 0
            || (*fb).width > 64
            || (*fb).height == 0
            || (*fb).height > 64
            || (*fb).modifier != 0
            || (*state).src_x != 0
            || (*state).src_y != 0
            || (*state).src_w != (*fb).width << 16
            || (*state).src_h != (*fb).height << 16
            || (*state).crtc_w != (*fb).width
            || (*state).crtc_h != (*fb).height
            || (*state).rotation != b::DRM_MODE_ROTATE_0
            || !matches!(source(fb), Ok(Source::Shadow(_)))
        {
            return EINVAL.to_errno();
        }
        0
    }
}

unsafe extern "C" fn update_cursor(plane: *mut b::drm_plane, _commit: *mut b::drm_atomic_commit) {
    // SAFETY: DRM has swapped states and mapped shadow FB pixels via begin_access.
    unsafe {
        let slot = kernel::container_of!(plane, HeadSlot, cursor);
        let state = (*plane).state;
        let fb = (*state).fb;
        let crtc = (*state).crtc;
        let head = (*slot).head_index;
        if fb.is_null() || crtc.is_null() || !(*(*crtc).state).active {
            if (*slot).cursor_fb_id != 0 {
                (*slot).cursor_fb_id = 0;
                let _ = super::kms_cursor((*plane).dev, head, None, 0, 0, false);
            }
            return;
        }
        let fb_id = (*fb).base.id;
        let x = (*state).crtc_x;
        let y = (*state).crtc_y;
        if fb_id == (*slot).cursor_fb_id {
            if let Err(err) = super::kms_cursor((*plane).dev, head, None, x, y, true) {
                pr_warn!("GA106 HW CURSOR move head={} failed {:?}\n", head, err);
            }
            return;
        }
        let shadow = kernel::container_of!(state, b::drm_shadow_plane_state, base);
        let map = (*shadow).data[0];
        if map.is_iomem || map.__bindgen_anon_1.vaddr.is_null() {
            return;
        }
        let mut buf = KVec::new();
        if buf.resize(64 * 64 * 4, 0u8, GFP_KERNEL).is_err() {
            return;
        }
        let src_ptr = map.__bindgen_anon_1.vaddr.cast::<u8>();
        let w = (*fb).width.min(64) as usize;
        let h = (*fb).height.min(64) as usize;
        let pitch = (*fb).pitches[0] as usize;
        let off = (*fb).offsets[0] as usize;
        for row in 0..h {
            let src_row = src_ptr.add(off + row * pitch);
            let dst_row = buf.as_mut_ptr().add(row * 64 * 4);
            ptr::copy_nonoverlapping(src_row, dst_row, w * 4);
        }
        match super::kms_cursor((*plane).dev, head, Some(&buf), x, y, false) {
            Ok(()) => (*slot).cursor_fb_id = fb_id,
            Err(err) => pr_warn!("GA106 HW CURSOR update head={} failed {:?}\n", head, err),
        }
    }
}

unsafe extern "C" fn disable_cursor(plane: *mut b::drm_plane, _commit: *mut b::drm_atomic_commit) {
    // SAFETY: Callback installed exclusively on HeadSlot::cursor.
    unsafe {
        let slot = kernel::container_of!(plane, HeadSlot, cursor);
        let head = (*slot).head_index;
        (*slot).cursor_fb_id = 0;
        let _ = super::kms_cursor((*plane).dev, head, None, 0, 0, false);
    }
}

static CONFIG: b::drm_mode_config_funcs = b::drm_mode_config_funcs {
    fb_create: Some(b::drm_gem_fb_create_with_dirty),
    atomic_check: Some(atomic_check),
    atomic_commit: Some(b::drm_atomic_helper_commit),
    ..pin_init::zeroed()
};

static CONFIG_HELPERS: b::drm_mode_config_helper_funcs = b::drm_mode_config_helper_funcs {
    atomic_commit_tail: Some(b::drm_atomic_helper_commit_tail_rpm),
    ..pin_init::zeroed()
};

static PLANE: b::drm_plane_funcs = b::drm_plane_funcs {
    update_plane: Some(b::drm_atomic_helper_update_plane),
    disable_plane: Some(b::drm_atomic_helper_disable_plane),
    destroy: Some(b::drm_plane_cleanup),
    atomic_create_state: Some(b::drm_gem_create_shadow_plane_state),
    atomic_duplicate_state: Some(b::drm_gem_duplicate_shadow_plane_state),
    atomic_destroy_state: Some(b::drm_gem_destroy_shadow_plane_state),
    ..pin_init::zeroed()
};

static PLANE_HELPERS: b::drm_plane_helper_funcs = b::drm_plane_helper_funcs {
    prepare_fb: Some(b::drm_gem_plane_helper_prepare_fb),
    begin_fb_access: Some(begin_access),
    end_fb_access: Some(end_access),
    atomic_check: Some(check_plane),
    atomic_update: Some(update),
    ..pin_init::zeroed()
};

static CURSOR_PLANE_HELPERS: b::drm_plane_helper_funcs = b::drm_plane_helper_funcs {
    prepare_fb: Some(b::drm_gem_plane_helper_prepare_fb),
    begin_fb_access: Some(begin_access),
    end_fb_access: Some(end_access),
    atomic_check: Some(check_cursor),
    atomic_update: Some(update_cursor),
    atomic_disable: Some(disable_cursor),
    ..pin_init::zeroed()
};

static CRTC: b::drm_crtc_funcs = b::drm_crtc_funcs {
    set_config: Some(b::drm_atomic_helper_set_config),
    page_flip: Some(b::drm_atomic_helper_page_flip),
    destroy: Some(b::drm_crtc_cleanup),
    atomic_create_state: Some(b::drm_atomic_helper_crtc_create_state),
    atomic_duplicate_state: Some(b::drm_atomic_helper_crtc_duplicate_state),
    atomic_destroy_state: Some(b::drm_atomic_helper_crtc_destroy_state),
    ..pin_init::zeroed()
};

static CRTC_HELPERS: b::drm_crtc_helper_funcs = b::drm_crtc_helper_funcs {
    mode_valid: Some(crtc_mode_valid),
    atomic_check: Some(check_crtc),
    atomic_enable: Some(enable_crtc),
    atomic_disable: Some(disable),
    ..pin_init::zeroed()
};

static ENCODER: b::drm_encoder_funcs = b::drm_encoder_funcs {
    destroy: Some(b::drm_encoder_cleanup),
    ..pin_init::zeroed()
};

static CONNECTOR: b::drm_connector_funcs = b::drm_connector_funcs {
    detect: Some(detect),
    fill_modes: Some(b::drm_helper_probe_single_connector_modes),
    destroy: Some(b::drm_connector_cleanup),
    atomic_create_state: Some(b::drm_atomic_helper_connector_create_state),
    atomic_duplicate_state: Some(b::drm_atomic_helper_connector_duplicate_state),
    atomic_destroy_state: Some(b::drm_atomic_helper_connector_destroy_state),
    ..pin_init::zeroed()
};

static CONNECTOR_HELPERS: b::drm_connector_helper_funcs = b::drm_connector_helper_funcs {
    get_modes: Some(get_modes),
    mode_valid: Some(connector_mode_valid),
    ..pin_init::zeroed()
};

/// Register multi-head CRTCs, primary planes, encoders and connectors.
///
/// # Safety
/// The caller owns an unpublished DRM device with MODESET and ATOMIC enabled.
pub(crate) unsafe fn init(
    dev: *mut b::drm_device,
    num_heads: u32,
    connectors: &[KmsConnector],
) -> Result<*mut KmsState> {
    let heads = (num_heads as usize).clamp(1, MAX_HEADS);
    let conns = connectors.len().min(MAX_CONNECTORS);
    if conns == 0 {
        return Err(ENODEV);
    }
    // SAFETY: The managed allocation belongs to dev until its final release.
    let kms =
        unsafe { b::drmm_kmalloc(dev, size_of::<KmsState>(), b::GFP_KERNEL) }.cast::<KmsState>();
    if kms.is_null() {
        return Err(ENOMEM);
    }
    // SAFETY: Exclusive access during device probe; DRM unwinds via drmm on failure.
    unsafe {
        kms.write_bytes(0, 1);
        (*kms).num_heads = heads as u32;
        (*kms).num_connectors = conns as u32;

        to_result(b::drmm_mode_config_init(dev))?;
        (*dev).mode_config.min_width = 1;
        (*dev).mode_config.min_height = 1;
        (*dev).mode_config.max_width = 8192;
        (*dev).mode_config.max_height = 8192;
        (*dev).mode_config.cursor_width = 64;
        (*dev).mode_config.cursor_height = 64;
        (*dev).mode_config.preferred_depth = 24;
        (*dev).mode_config.funcs = &CONFIG;
        (*dev).mode_config.helper_private = &CONFIG_HELPERS;

        let modifiers = if matches!(crate::module_parameters::rm_compat.value(), 1 | 2) {
            MODIFIERS.as_ptr()
        } else {
            ptr::null()
        };

        let mut crtc_mask = 0u32;
        for h in 0..heads {
            let slot = &raw mut (*kms).heads[h];
            (*slot).head_index = h as u32;
            (*slot).cursor_fb_id = 0;
            (*slot).state = kms;
            let primary = &raw mut (*slot).primary;
            let cursor = &raw mut (*slot).cursor;
            let crtc = &raw mut (*slot).crtc;
            to_result(b::drm_universal_plane_init(
                dev,
                primary,
                0,
                &PLANE,
                FORMATS.as_ptr(),
                FORMATS.len() as u32,
                modifiers,
                b::drm_plane_type_DRM_PLANE_TYPE_PRIMARY,
                ptr::null(),
            ))?;
            (*primary).helper_private = &PLANE_HELPERS;
            to_result(b::drm_universal_plane_init(
                dev,
                cursor,
                1u32 << h,
                &PLANE,
                CURSOR_FORMATS.as_ptr(),
                CURSOR_FORMATS.len() as u32,
                ptr::null(),
                b::drm_plane_type_DRM_PLANE_TYPE_CURSOR,
                ptr::null(),
            ))?;
            (*cursor).helper_private = &CURSOR_PLANE_HELPERS;
            to_result(b::drm_crtc_init_with_planes(
                dev,
                crtc,
                primary,
                cursor,
                &CRTC,
                ptr::null(),
            ))?;
            (*crtc).helper_private = &CRTC_HELPERS;
            to_result(b::drm_mode_crtc_set_gamma_size(crtc, 256))?;
            b::drm_crtc_enable_color_mgmt(crtc, 0, false, 256);
            crtc_mask |= 1u32 << (*crtc).index;
        }

        for (i, info) in connectors[..conns].iter().enumerate() {
            let slot = &raw mut (*kms).connectors[i];
            (*slot).display_id = info.display_id;
            (*slot).max_pixel_hz = info.max_pixel_hz;
            (*slot).is_dp = info.is_dp;
            (*slot).connected = info.connected;
            (*slot).state = kms;

            let encoder = &raw mut (*slot).encoder;
            let connector = &raw mut (*slot).connector;
            to_result(b::drm_encoder_init(
                dev,
                encoder,
                &ENCODER,
                b::DRM_MODE_ENCODER_TMDS as i32,
                ptr::null(),
            ))?;
            (*encoder).possible_crtcs = crtc_mask;
            let conn_type = if info.is_dp {
                b::DRM_MODE_CONNECTOR_DisplayPort as i32
            } else {
                b::DRM_MODE_CONNECTOR_HDMIA as i32
            };
            to_result(b::drm_connector_init(dev, connector, &CONNECTOR, conn_type))?;
            (*connector).helper_private = &CONNECTOR_HELPERS;
            (*connector).polled = b::DRM_CONNECTOR_POLL_HPD as u8;
            to_result(b::drm_connector_attach_encoder(connector, encoder))?;
            to_result(b::drm_connector_attach_vrr_capable_property(connector))?;
            b::drm_connector_attach_hdr_output_metadata_property(connector);
            let cs_ret = if info.is_dp {
                b::drm_mode_create_dp_colorspace_property(connector, 0)
            } else {
                b::drm_mode_create_hdmi_colorspace_property(connector, 0)
            };
            if cs_ret == 0 {
                let _ = b::drm_connector_attach_colorspace_property(connector);
            }
        }

        apply_connectors(kms, connectors);
        (*kms)
            .last_reprobe_ns
            .store(b::ktime_get_mono_fast_ns(), core::sync::atomic::Ordering::Relaxed);
        to_result(b::drm_mode_config_create_initial_state(dev))?;
        for i in 0..conns {
            let connector = &raw mut (*kms).connectors[i].connector;
            to_result(b::drm_connector_attach_max_bpc_property(connector, 8, 10))?;
        }
    }
    Ok(kms)
}

/// Handle an asynchronous hotplug notification by reprobing connectors and notifying DRM.
///
/// # Safety
/// `dev` must be a live registered Nova DRM device with an initialized `KmsState`.
pub(crate) unsafe fn handle_hotplug(dev: *mut b::drm_device) {
    // SAFETY: Caller holds a live registration guard; DRM hotplug event takes modeset locks internally.
    unsafe {
        let kms = super::kms_state_ptr(dev);
        if kms.is_null() {
            return;
        }
        if let Ok(fresh) = super::kms_reprobe(dev) {
            b::drm_modeset_lock_all(dev);
            apply_connectors(kms, &fresh);
            (*kms)
                .last_reprobe_ns
                .store(b::ktime_get_mono_fast_ns(), core::sync::atomic::Ordering::Relaxed);
            b::drm_modeset_unlock_all(dev);
            b::drm_kms_helper_hotplug_event(dev);
        }
    }
}

/// # Safety
/// The caller holds a live, initialized DRM device, blocks further frame
/// delivery and keeps the blank operation available until this call returns.
pub(crate) unsafe fn shutdown(dev: *mut b::drm_device) {
    // SAFETY: The helper locks all modeset objects while disabling all CRTCs.
    unsafe { b::drm_atomic_helper_shutdown(dev) };
}
