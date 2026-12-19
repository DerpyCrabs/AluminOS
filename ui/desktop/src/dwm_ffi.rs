//! Slice arguments are borrowed only during each call. The module copies any
//! retained text, rectangles and descriptors. Output routines receive exclusive
//! initialized buffers and return the required count when a buffer is too short.
#![allow(unsafe_code)]
use super::{DesktopCommand, Error, Frame, Image, Rect};
use alloc::vec::Vec;
use aluminos_scene::PixelFormat;
mod abi {
    include!(concat!(env!("OUT_DIR"), "/desktop_wm_ffi.rs"));
}
pub(super) use abi::{
    App, Candidate, Control, Input, Layer, Place, Popup, Route, Slot, Surface, WindowInfo, dwm_add,
    dwm_anchor, dwm_app, dwm_begin_close, dwm_begin_move, dwm_cancel, dwm_client, dwm_composed,
    dwm_control, dwm_copy, dwm_cursor, dwm_cursor_plane, dwm_destroy, dwm_detach, dwm_direct,
    dwm_direction, dwm_dismiss, dwm_edge, dwm_finish_close, dwm_first_view, dwm_fit, dwm_focus,
    dwm_for_view, dwm_full_bounds, dwm_fullscreen, dwm_handoff, dwm_hit, dwm_hover, dwm_invalidate,
    dwm_layer, dwm_live, dwm_max_bounds, dwm_maximize, dwm_merge, dwm_minimize, dwm_monitor,
    dwm_move_focused, dwm_nearest, dwm_new_view, dwm_occluded, dwm_open_popup, dwm_opening,
    dwm_output, dwm_placement, dwm_popup, dwm_popup_at, dwm_popup_height, dwm_popup_hit,
    dwm_ready_popup, dwm_reflow, dwm_register, dwm_remove, dwm_reopen, dwm_request, dwm_resizable,
    dwm_resize, dwm_route, dwm_scale, dwm_scanout, dwm_select, dwm_set_bounds, dwm_show_desktop,
    dwm_snap, dwm_space, dwm_stack, dwm_summary, dwm_switch, dwm_tab, dwm_third, dwm_tile,
    dwm_title, dwm_unframe, dwm_window, dwm_work_area, dwm_workspace,
};

#[derive(Debug)]
pub(super) struct Owner(pub u64);
impl Owner {
    pub fn new(width: u32, height: u32, first: u64) -> Result<Self, Error> {
        match abi::dwm_create(width, height, first) {
            0 => Err(Error::NoSpace),
            id => Ok(Self(id)),
        }
    }
    pub fn copy(source: u64) -> Result<Self, Error> {
        let next = Self::new(1, 1, 1)?;
        if !abi::dwm_copy(source, next.0) {
            return Err(Error::NoSpace);
        }
        Ok(next)
    }
    pub fn into_handle(self) -> u64 {
        core::mem::ManuallyDrop::new(self).0
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        abi::dwm_destroy(self.0);
    }
}

impl From<Rect> for abi::Rect {
    fn from(r: Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}
impl From<abi::Rect> for Rect {
    fn from(r: abi::Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}
impl From<super::Point> for abi::Point {
    fn from(p: super::Point) -> Self {
        Self { x: p.x, y: p.y }
    }
}
impl From<abi::Point> for super::Point {
    fn from(p: abi::Point) -> Self {
        Self { x: p.x, y: p.y }
    }
}
impl abi::Rect {
    pub fn valid(self) -> Option<Rect> {
        (self.width != 0 && self.height != 0).then(|| self.into())
    }
}
impl abi::Point {
    pub fn valid(self) -> Option<super::Point> {
        (self.x >= 0 && self.y >= 0).then(|| self.into())
    }
}
impl Surface {
    pub fn cpu(token: u64, i: &Image) -> Self {
        Self {
            token,
            width: i.width(),
            height: i.height(),
            stride: i.stride(),
            gpu: false,
            opaque: i.is_opaque(),
            bgra: i.format() == PixelFormat::Bgra8Premultiplied,
        }
    }
    pub fn gpu(token: u64, i: &super::GpuImage) -> Self {
        Self {
            token,
            width: i.width(),
            height: i.height(),
            stride: 0,
            gpu: true,
            opaque: i.is_opaque(),
            bgra: i.format() == PixelFormat::Bgra8Premultiplied,
        }
    }
}
// Both generated records have the C layout. Check every field before borrowing
// scene rectangles as a single array. All array borrows end at the call.
const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    assert!(size_of::<Rect>() == size_of::<abi::Rect>());
    assert!(align_of::<Rect>() == align_of::<abi::Rect>());
    assert!(offset_of!(Rect, x) == offset_of!(abi::Rect, x));
    assert!(offset_of!(Rect, y) == offset_of!(abi::Rect, y));
    assert!(offset_of!(Rect, width) == offset_of!(abi::Rect, width));
    assert!(offset_of!(Rect, height) == offset_of!(abi::Rect, height));
};
fn changes(rects: Option<&[Rect]>) -> (*const abi::Rect, usize) {
    rects.map_or((core::ptr::null(), 0), |s| (s.as_ptr().cast(), s.len()))
}
fn bytes(s: &[u8]) -> abi::Bytes {
    abi::Bytes {
        ptr: s.as_ptr(),
        len: s.len(),
    }
}
fn text(s: Option<&str>) -> abi::Bytes {
    s.map_or(
        abi::Bytes {
            ptr: core::ptr::null(),
            len: 0,
        },
        |s| bytes(s.as_bytes()),
    )
}
fn query(source: Place, app: &str, path: Option<&str>, media: Option<&str>) -> abi::Query {
    abi::Query {
        source,
        app: text(Some(app)),
        path: text(path),
        media: text(media),
    }
}

pub fn rule(h: u64, from: Place, r: &super::launch_rules::Rule, to: Route) -> bool {
    let q = query(
        from,
        &r.app,
        r.directory.as_deref(),
        r.media_type.as_deref(),
    );
    // SAFETY: The query borrows the strings from r until the call returns.
    unsafe { abi::dwm_rule(h, q, to) }
}
pub fn resolve(h: u64, from: Place, app: &str, path: Option<&str>, media: Option<&str>) -> Route {
    unsafe { abi::dwm_resolve(h, query(from, app, path, media)) }
}
pub fn batch(
    h: u64,
    version: u32,
    current: u64,
    expected: u64,
    list: &[DesktopCommand<'_>],
) -> Result<u64, Error> {
    use DesktopCommand::*;
    let mut commands = Vec::new();
    commands
        .try_reserve_exact(list.len())
        .map_err(|_| Error::NoSpace)?;
    for &command in list {
        let mut c = abi::Command {
            kind: 0,
            id: 0,
            other: 0,
            place: Place::default(),
            value: 0,
            text: text(None),
        };
        c.kind = match command {
            Rename { output, slot, name } => {
                c.place = Place { output, slot };
                c.text = text(Some(name));
                0
            }
            Wallpaper {
                output,
                slot,
                image,
            } => {
                c.place = Place { output, slot };
                c.text = text(Some(image));
                1
            }
            Switch { output, slot } => {
                c.place = Place { output, slot };
                2
            }
            Opening {
                output,
                slot,
                value,
            } => {
                c.place = Place { output, slot };
                c.value = value as u32;
                3
            }
            ShowDesktop { output } => {
                c.place.output = output;
                4
            }
            Select(id) => {
                c.id = id.raw();
                5
            }
            Minimize(id) => {
                c.id = id.raw();
                6
            }
            Merge { source, target } => {
                c.id = source.raw();
                c.other = target.raw();
                7
            }
            Detach(id) => {
                c.id = id.raw();
                8
            }
            Transfer {
                group,
                output,
                slot,
            } => {
                c.id = group.0;
                c.place = Place { output, slot };
                9
            }
            UiScale { percent } => {
                c.value = percent;
                10
            }
        };
        commands.push(c);
    }
    // SAFETY: Each text field borrows a string from list, live through the call.
    Ok(unsafe {
        abi::dwm_batch(
            h,
            version,
            current,
            expected,
            commands.as_ptr(),
            commands.len(),
        )
    })
}
pub fn label(h: u64, a: Place, wall: bool, out: &mut [u8]) -> usize {
    unsafe { abi::dwm_label(h, a, wall, out.as_mut_ptr(), out.len()) }
}

// Each final pointer and count is derived from one live slice.
macro_rules! inputs {
    ($($name:ident => $call:ident ($($arg:ident:$ty:ty),* ; $elem:ty) -> $ret:ty;)*) => {$(
        pub fn $name($($arg:$ty,)* s:&[$elem])->$ret {
            unsafe { abi::$call($($arg,)* s.as_ptr().cast(), s.len()) }
        }
    )*}
}
inputs! {
    input=>dwm_input(h:u64;Input)->bool;
    measure=>dwm_measure(h:u64;Rect)->bool;
    damaged=>dwm_damaged(h:u64,index:usize;Rect)->bool;
    transient=>dwm_transient(h:u64,image:Surface,offset:abi::Point,view:abi::Rect;Rect)->bool;
    decorate=>dwm_decorate(h:u64,id:u64,view:u64,generation:u64,image:Surface;Control)->bool;
}
pub fn outputs(h: u64, s: &[Rect], horizontal: bool) -> bool {
    unsafe { abi::dwm_outputs(h, s.as_ptr().cast(), s.len(), horizontal) }
}
pub fn restore(h: u64, list: &[Candidate], target: u64) -> i32 {
    unsafe { abi::dwm_restore_switch_order(h, list.as_ptr(), list.len(), target) }
}
pub fn shell(
    h: u64,
    frame: Rect,
    image: Surface,
    areas: &[Rect],
    controls: &[Control],
    damage: Option<&[Rect]>,
) -> bool {
    let (ptr, n) = changes(damage);
    unsafe {
        abi::dwm_shell(
            h,
            frame.into(),
            image,
            areas.as_ptr().cast(),
            areas.len(),
            controls.as_ptr(),
            controls.len(),
            ptr,
            n,
        )
    }
}
pub fn browser(
    h: u64,
    id: u64,
    layout: u64,
    configure: u64,
    image: Surface,
    panes: &[Layer],
    damage: Option<&[Rect]>,
) -> bool {
    let (ptr, n) = changes(damage);
    unsafe {
        abi::dwm_browser(
            h,
            id,
            layout,
            configure,
            image,
            panes.as_ptr(),
            panes.len(),
            ptr,
            n,
        )
    }
}
macro_rules! publications {
    ($($name:ident => $call:ident ($($arg:ident:$ty:ty),*);)*) => {$(
        pub fn $name($($arg:$ty,)* damage:Option<&[Rect]>)->bool {
            let (ptr,n)=changes(damage);
            unsafe { abi::$call($($arg,)* ptr, n) }
        }
    )*}
}
publications! {
    popup=>dwm_publish_popup(h:u64,view:u64,serial:u64,image:Surface);
    body=>dwm_body(h:u64,id:u64,image:Surface,configure:u64,previous:u64,publication:u64);
    child=>dwm_child(h:u64,id:u64,layer:Layer,quiet:bool);
}

fn read_rects(out: &mut Vec<Rect>, read: impl Fn(&mut [Rect]) -> usize) -> Result<(), Error> {
    out.resize(out.capacity(), Rect::default());
    let mut count = read(out);
    if count > out.len() {
        out.try_reserve_exact(count - out.len())
            .map_err(|_| Error::NoSpace)?;
        out.resize(count, Rect::default());
        count = read(out);
        if count > out.len() {
            return Err(Error::NoSpace);
        }
    }
    out.truncate(count);
    Ok(())
}
pub fn regions_into(h: u64, id: u64, kind: u32, out: &mut Vec<Rect>) -> Result<(), Error> {
    read_rects(out, |dst| unsafe {
        abi::dwm_regions(h, id, kind, dst.as_mut_ptr().cast(), dst.len())
    })
}
pub fn regions(h: u64, id: u64, kind: u32) -> Result<Vec<Rect>, Error> {
    let mut out = Vec::new();
    regions_into(h, id, kind, &mut out)?;
    Ok(out)
}
pub fn cpu_damage(old: Option<&Image>, new: &Image) -> Result<Option<Vec<Rect>>, Error> {
    let Some(old) = old.filter(|old| old.width() == new.width() && old.height() == new.height())
    else {
        return Ok(None);
    };
    let mut out = Vec::new();
    read_rects(&mut out, |dst| unsafe {
        abi::dwm_cpu_damage(
            Surface::cpu(1, old),
            bytes(old.bytes()),
            Surface::cpu(2, new),
            bytes(new.bytes()),
            dst.as_mut_ptr().cast(),
            dst.len(),
        )
    })?;
    Ok(Some(out))
}
pub fn proof(h: u64, id: u64, token: u64, image: &Image, frame: &Frame) -> abi::Proof {
    let dst = Surface {
        width: frame.width(),
        height: frame.height(),
        stride: frame.stride(),
        bgra: frame.format() == PixelFormat::Bgra8Premultiplied,
        ..Default::default()
    };
    unsafe {
        abi::dwm_proof(
            h,
            id,
            token,
            bytes(image.bytes()),
            dst,
            bytes(frame.bytes()),
        )
    }
}
pub fn snapshot(h: u64, id: u64, token: u64, next: u64, src: &[u8], dst: &mut [u8]) -> usize {
    // SAFETY: dst is exclusive and cannot overlap src. Both lengths are in bytes.
    unsafe { abi::dwm_snapshot(h, id, token, next, bytes(src), dst.as_mut_ptr(), dst.len()) }
}
pub fn outside(h: u64, frame: Rect, body: Rect) -> Result<[Rect; 4], Error> {
    let mut out = [Rect::default(); 4];
    let count = unsafe {
        abi::dwm_outside(
            h,
            frame.into(),
            body.into(),
            out.as_mut_ptr().cast(),
            out.len(),
        )
    };
    if count != 4 {
        return Err(Error::InvalidFrame);
    }
    Ok(out)
}
