//! Stable application handles for the lifetime of an enumerated USB function.
use alloc::vec::Vec;
use aluminos_usb::{controller::{Bus, Controller, DeviceId}, video::{Encoding, Mode}};

struct Camera {
    owner: usize,
    device: DeviceId,
    handle: u64,
    modes: Vec<Mode>,
    session: Option<Session>,
}

struct Catalog {
    next: u64,
    cameras: Vec<Camera>,
}

static CATALOG: crate::local_lock::LocalLock<Catalog> = crate::local_lock::LocalLock::new(Catalog { next: 1, cameras: Vec::new() });

pub(super) fn refresh<B: Bus>(owner: usize, controller: &Controller<B>) {
    CATALOG.with(|catalog| {
        catalog.cameras.retain(|camera| camera.owner != owner ||
            controller.video_devices().any(|(device, _)| device == camera.device));
        for (device, modes) in controller.video_devices() {
            if catalog.cameras.iter().any(|c| c.owner == owner && c.device == device) { continue; }
            let handle = catalog.next;
            let Some(next) = handle.checked_add(1) else { break };
            let mut advertised = Vec::new();
            if advertised.try_reserve_exact(modes.len()).is_err() || catalog.cameras.try_reserve(1).is_err() { break }
            advertised.extend_from_slice(modes);
            catalog.cameras.push(Camera { owner, device, handle, session: None, modes: advertised });
            catalog.next = next;
        }
    });
}

pub(super) fn remove_owner(owner: usize) {
    CATALOG.with(|catalog| catalog.cameras.retain(|c| c.owner != owner));
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_camera_v1_next(previous: u64) -> u64 {
    CATALOG.with(|catalog| catalog.cameras.iter()
        .find(|c| c.handle > previous).map_or(0, |c| c.handle))
}

#[repr(C)]
#[derive(Default)]
pub struct CameraMode {
    encoding: u32,
    width: u32,
    height: u32,
    interval_100ns: u32,
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_camera_v1_mode(handle: u64, index: u32) -> CameraMode {
    CATALOG.with(|catalog| {
        catalog.cameras.iter().find(|c| c.handle == handle)
            .and_then(|c| c.modes.get(index as usize)).map_or_else(CameraMode::default, |m| CameraMode {
                encoding: match m.encoding { Encoding::Mjpeg => 1, Encoding::Yuy2 => 2 },
                width: m.width.into(), height: m.height.into(), interval_100ns: m.interval_100ns,
            })
    })
}

struct Session {
    token: u64,
    mode: Mode,
    started: bool,
    frame: Vec<u8>,
    stamp: u64,
}

fn session<R>(token: u64, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
    CATALOG.with(|catalog| catalog.cameras.iter_mut()
        .filter_map(|c| c.session.as_mut()).find(|s| s.token == token).map(f))
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_camera_v1_open(handle: u64, index: u32) -> u64 {
    let token = CATALOG.with(|catalog| {
        let token = catalog.next;
        let next = token.checked_add(1)?;
        let camera = catalog.cameras.iter_mut().find(|c| c.handle == handle)?;
        if camera.session.is_some() { return None; }
        let mode = *camera.modes.get(index as usize)?;
        camera.session = Some(Session { token, mode, started: false, frame: Vec::new(), stamp: 0 });
        catalog.next = next;
        Some(token)
    });
    if token.is_some() { super::request_owner_wake(); }
    token.unwrap_or(0)
}

pub(super) fn pending(owner: usize) -> Option<(DeviceId, Mode, u64)> {
    CATALOG.with(|catalog| {
        catalog.cameras.iter_mut().filter(|c| c.owner == owner).find_map(|c| {
            let s = c.session.as_mut()?;
            if s.started { return None; }
            s.started = true;
            Some((c.device, s.mode, s.token))
        })
    })
}

pub(crate) fn camera_frame(token: u64) -> Option<(u16, u16, Vec<u8>)> {
    session(token, |s| {
        (s.mode.encoding == Encoding::Yuy2)
            .then(|| (s.mode.width, s.mode.height, core::mem::take(&mut s.frame)))
    }).flatten()
}

pub(super) fn active(token: u64) -> bool { session(token, |_| ()).is_some() }
pub(super) fn publish(token: u64, frame: &mut Vec<u8>, stamp: u64) {
    session(token, |s| { core::mem::swap(frame, &mut s.frame); s.stamp = stamp; });
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_camera_v1_close(token: u64) {
    let retired = CATALOG.with(|catalog| catalog.cameras.iter_mut()
        .find(|camera| camera.session.as_ref().is_some_and(|s| s.token == token))
        .and_then(|camera| camera.session.take()));
    drop(retired);
    super::request_owner_wake();
}

#[repr(C)]
pub struct CameraFrame { pixels: *const u8, bytes: usize, stamp_ns: u64, lease: *mut Vec<u8>, status: u32 }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_camera_v1_acquire(token: u64) -> CameraFrame {
    let available = session(token, |s| {
        if s.frame.is_empty() { None } else { Some((core::mem::take(&mut s.frame), s.stamp)) }
    });
    let missing = available.is_none();
    if let Some((frame, stamp_ns)) = available.flatten() {
        if let Ok(lease) = alloc::boxed::Box::try_new(frame) {
            return CameraFrame { pixels: lease.as_ptr(), bytes: lease.len(), stamp_ns,
                lease: alloc::boxed::Box::into_raw(lease), status: 1 };
        }
    }
    CameraFrame { pixels: core::ptr::null(), bytes: 0, stamp_ns: 0,
        lease: core::ptr::null_mut(), status: if missing { 2 } else { 0 } }
}

/// # Safety
/// The trusted caller returns the exact live lease once, after finishing all pixel reads.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_camera_v1_release(lease: *mut Vec<u8>) {
    if !lease.is_null() { drop(unsafe { alloc::boxed::Box::from_raw(lease) }); }
}
