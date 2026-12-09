// SPDX-License-Identifier: MIT
//! Native view-owned controller ABI. See ADR 0142.
use alloc::{boxed::Box, collections::BTreeMap, sync::Arc};
use core::{ffi::c_void, slice};
use derpbird_webui::viewport::WindowLayout;
use derpbird_webui::webui::Controller;

struct Window {
    view: u64,
    controller: Controller,
}

// UI-owner publications supersede earlier unpublished layouts for the same
// window. No VM, C++ view pointer or mutable controller crosses this boundary.
static PENDING: crate::local_lock::LocalLock<BTreeMap<u64, (u64, Arc<WindowLayout>)>> =
    crate::local_lock::LocalLock::new(BTreeMap::new());

struct NativeBrowserHost(u64);

impl derpbird_webui::webui::BrowserHost for NativeBrowserHost {
    fn publish_layout(&mut self, generation: u64, layout: Arc<WindowLayout>) {
        drop(PENDING.with(|pending| pending.insert(self.0, (generation, layout))));
        crate::browser_guest::wake_foreground();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_derpbird_window_create(
    view: u64,
    private: bool,
    input: *const u8,
    len: usize,
) -> *mut c_void {
    if view == 0 || input.is_null() || len == 0 || len > 8192 {
        return core::ptr::null_mut();
    }
    // SAFETY: the view owner lends the encoded, validated launch URL until return.
    let bytes = unsafe { slice::from_raw_parts(input, len) };
    let Ok(url) = core::str::from_utf8(bytes) else {
        return core::ptr::null_mut();
    };
    let mut controller = Controller::new(private);
    if controller.window.open(url.into(), None).is_err() {
        return core::ptr::null_mut();
    }
    Box::into_raw(Box::new(Window {
        view,
        controller,
    }))
    .cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_derpbird_window_closes_with(handle: *const c_void, id: u64, group: bool) -> bool {
    // The calling UI owner retains the window until this synchronous lookup returns.
    let Some(window) = (unsafe { handle.cast::<Window>().as_ref() }) else { return false };
    let target = derpbird_core::TabId(id);
    if !window.controller.window.selected().tabs().ordered().iter().any(|tab| tab.id == target && (!group || tab.parent.is_none())) { return false; }
    let mut tabs = window.controller.window.workspaces().iter()
        .flat_map(|workspace| workspace.tabs().ordered());
    tabs.all(|tab| tab.id == target || (group && tab.parent == Some(target)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_derpbird_window_destroy(handle: *mut c_void) {
    // SAFETY: the C++ owner drops exactly once on the view thread.
    let window = unsafe { Box::from_raw(handle.cast::<Window>()) };
    drop(PENDING.with(|pending| pending.remove(&window.view)));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_derpbird_window_request(
    handle: *mut c_void,
    input: *const u8,
    len: usize,
    width: u32,
    height: u32,
    scale_millis: u32,
    storage_context: *mut c_void,
    save: extern "C" fn(*mut c_void, *const u8, usize) -> bool,
    context: *mut c_void,
    reply: extern "C" fn(*mut c_void, *const u8, usize),
) -> bool {
    if handle.is_null() || input.is_null() || len > 33 * 1024 * 1024 {
        return false;
    }
    // SAFETY: the view owner lends its exclusive controller and serialized request
    // through this call. The reply copies the bytes before this function returns.
    let (window, bytes) = unsafe {
        (
            &mut *handle.cast::<Window>(),
            slice::from_raw_parts(input, len),
        )
    };
    struct Storage(
        *mut c_void,
        extern "C" fn(*mut c_void, *const u8, usize) -> bool,
    );
    impl derpbird_webui::preferences::ProfileStorage for Storage {
        fn save_preferences(
            &mut self,
            bytes: &[u8],
        ) -> Result<(), derpbird_webui::webui::RequestError> {
            (self.1)(self.0, bytes.as_ptr(), bytes.len())
                .then_some(())
                .ok_or(derpbird_webui::webui::RequestError::Storage)
        }
    }
    let result = match window
        .controller
        .request_bytes(bytes, &mut Storage(storage_context, save))
    {
        Ok(result) => result,
        Err(err) => {
            crate::browser_guest::native_failure(format_args!(
                "derpbird-request rejected err={err:?} bytes={}",
                core::str::from_utf8(&bytes[..bytes.len().min(160)]).unwrap_or("<non-utf8>")
            ));
            return false;
        }
    };
    window.controller.publish_layout(width, height, scale_millis, &mut NativeBrowserHost(window.view));
    reply(context, result.as_ptr(), result.len());
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_derpbird_change_bookmarks(
    input: *const u8,
    len: usize,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, *const u8, usize) -> bool,
) -> bool {
    if input.is_null() || len > 16 * 1024 * 1024 {
        return false;
    }
    // SAFETY: the frontend lends the serialized tree and message for this call.
    let bytes = unsafe { slice::from_raw_parts(input, len) };
    derpbird_webui::bookmarks::change_bytes(bytes)
        .is_ok_and(|tree| receive(context, tree.as_ptr(), tree.len()))
}

unsafe extern "C" {
    fn aluminos_derpbird_open_content(
        view: u64,
        source: u64,
        parent: u64,
        tab: u64,
        navigation: u64,
        inspected_tab: u64,
        width: u32,
        height: u32,
        url: *const u8,
        len: usize,
    ) -> u32;
    fn aluminos_derpbird_navigate(view: u64, navigation: u64, url: *const u8, len: usize) -> u32;
    fn aluminos_shell_v1_resize(view: u64, width: u32, height: u32) -> u32;
    fn aluminos_shell_v1_configure_ready(view: u64);
    fn aluminos_shell_v1_close(view: u64) -> u32;
    fn aluminos_shell_v1_stopped(view: u64) -> u32;
    fn aluminos_shell_v1_forget_stopped(view: u64);
}

pub(crate) fn poll() {
    let owner = crate::browser_owner::shell_owner();
    let pending = PENDING.with(core::mem::take);
    for (parent, (generation, layout)) in pending {
        let admitted = owner.state(|s| {
            let Some(window) = s.window_for_view(parent) else {
                return false;
            };
            if s.shell_browser_closes.iter().any(|(id, _)| *id == parent) {
                return false;
            }
            let frames = s.browser_frames.entry(parent).or_insert_with(|| {
                crate::derpbird_frames::Frames::new(window, generation, layout.clone())
            });
            if frames.generation != generation {
                frames.update(generation, layout.clone());
                frames.retire_closed();
            }
            true
        });
        if !admitted {
            continue;
        }
        let mut retry = false;
        let detached = owner.state(|s| {
            let frames = s.browser_frames.get_mut(&parent).unwrap();
            let desired = |view: u64| layout.documents.iter().any(|d|
                d.detached && frames.views.get(&d.id.0) == Some(&view));
            let stale: alloc::vec::Vec<_> = frames.detached.iter().filter(|(view,_)| !desired(**view))
                .map(|(&view,&app)|(view,app)).collect();
            for (view, app) in stale {
                s.window_registry.unframe_surface(&mut s.desktop, app, aluminos_desktop::shell::ViewId(view))
                    .expect("remove inspector frame");
                frames.detached.remove(&view);
                s.shell_revision += 1;
            }
            let mut configure = alloc::vec::Vec::new();
            for document in layout.documents.iter().filter(|d| d.detached) {
                let Some(&view) = frames.views.get(&document.id.0) else { continue };
                if frames.detached.contains_key(&view) { continue; }
                let output = aluminos_desktop::shell::active_output(&s.desktop);
                let scale = s.desktop.ui_scale_percent();
                let title_height = s.desktop.title_height();
                let preferred = aluminos_scene::Rect {
                    x: output.x.saturating_add(((64 * scale + 50) / 100) as i32),
                    y: output.y.saturating_add(((80 * scale + 50) / 100) as i32),
                    width: ((720 * scale + 50) / 100).max(1),
                    height: ((480 * scale + 50) / 100).max(title_height.saturating_add(1)),
                };
                let Ok(bounds) = aluminos_desktop::shell::fit_on_output_for(
                    preferred,
                    output,
                    s.desktop.panel_height(),
                    title_height,
                ) else { retry=true; continue };
                let Ok(app) = s.window_registry.frame_surface(&mut s.desktop,aluminos_desktop::shell::ViewId(view),bounds)
                    else { retry=true; continue };
                frames.detached.insert(view,app);
                s.shell_revision += 1;
                configure.push((view,bounds.width,bounds.height.saturating_sub(title_height)));
            }
            s.retire_configures();
            configure
        });
        for (view,width,height) in detached {
            // SAFETY: the desktop retains this already open inspector producer.
            if unsafe { aluminos_shell_v1_resize(view,width,height) } != 0 {
                owner.state(|s| {
                    let app = s.browser_frames.get_mut(&parent).unwrap().detached.remove(&view).unwrap();
                    s.window_registry.unframe_surface(&mut s.desktop,app,aluminos_desktop::shell::ViewId(view))
                        .expect("undo inspector frame");
                    s.retire_configures();
                    s.shell_revision += 1;
                });
                retry=true;
            }
        }
        for pane in layout.panes.iter().flatten() {
            let Some(document) = layout.documents.iter().find(|d| d.id == pane.tab) else {
                continue;
            };
            let url = &document.url;
            let existing =
                owner.state(|s| s.browser_frames[&parent].views.get(&pane.tab.0).copied());
            let (w, h) = (pane.rect.width, pane.rect.height);
            if let Some(view) = existing {
                let navigated = owner.state(|s| {
                    s.browser_frames[&parent].navigation.get(&view) == Some(&document.navigation)
                });
                if !navigated {
                    // SAFETY: the native call parses the URL before queuing the view operation.
                    let status = unsafe {
                        aluminos_derpbird_navigate(
                            view,
                            document.navigation,
                            url.as_ptr(),
                            url.len(),
                        )
                    };
                    if status != 0 {
                        retry = true;
                        continue;
                    }
                    owner.state(|s| {
                        s.browser_frames
                            .get_mut(&parent)
                            .unwrap()
                            .navigation
                            .insert(view, document.navigation)
                    });
                }
                // SAFETY: the owner registered this producer and supplies a bounded viewport.
                retry |= unsafe { aluminos_shell_v1_resize(view, w, h) } != 0;
            } else {
                let view = owner.state(|s| s.window_registry.allocate_surface_view().ok());
                let Some(view) = view else {
                    retry = true;
                    break;
                };
                owner.state(|s| {
                    s.browser_frames
                        .get_mut(&parent)
                        .unwrap()
                        .views
                        .insert(pane.tab.0, view.0)
                });
                let source = document
                    .duplicate_of
                    .and_then(|id| {
                        owner.state(|s| s.browser_frames[&parent].views.get(&id.0).copied())
                    })
                    .unwrap_or(0);
                // SAFETY: open copies the borrowed URL before posting the navigation.
                if unsafe {
                    aluminos_derpbird_open_content(
                        view.0,
                        source,
                        parent,
                        pane.tab.0,
                        document.navigation,
                        document.inspected_tab.map_or(0, |id| id.0),
                        w,
                        h,
                        url.as_ptr(),
                        url.len(),
                    )
                } != 0
                {
                    owner.state(|s| {
                        s.browser_frames
                            .get_mut(&parent)
                            .unwrap()
                            .views
                            .remove(&pane.tab.0)
                    });
                    retry = true;
                } else {
                    owner.state(|s| {
                        s.browser_frames
                            .get_mut(&parent)
                            .unwrap()
                            .navigation
                            .insert(view.0, document.navigation)
                    });
                }
            }
        }
        // SAFETY: the owner queues a new chrome recording with this generation.
        unsafe {
            aluminos_shell_v1_configure_ready(parent);
        }
        if retry {
            PENDING.with(|pending| pending.entry(parent).or_insert((generation, layout)).0);
        }
    }
    let retiring = owner.state(|s| {
        s.browser_frames
            .iter()
            .flat_map(|(&parent, frames)| {
                frames
                    .retiring
                    .iter()
                    .map(move |(&view, &started)| (parent, view, started))
            })
            .collect::<alloc::vec::Vec<_>>()
    });
    for (parent, view, started) in retiring {
        owner.state(|s| {
            if let Some(app) = s.browser_frames.get_mut(&parent).unwrap().detached.remove(&view) {
                s.window_registry.unframe_surface(&mut s.desktop,app,aluminos_desktop::shell::ViewId(view))
                    .expect("retire inspector frame");
                s.retire_configures();
                s.shell_revision += 1;
            }
        });
        if !started {
            // SAFETY: this is the unique owner of the registered view's close request.
            let status = unsafe { aluminos_shell_v1_close(view) };
            if status == 7 {
                continue;
            } // Native browser command queue is full.
            assert_eq!(status, 0, "DerpBird child close admission");
            owner.state(|s| {
                s.browser_frames
                    .get_mut(&parent)
                    .unwrap()
                    .retiring
                    .insert(view, true)
            });
        }
        // SAFETY: the owner releases the retirement token only after GPU and WebContent completion.
        if unsafe { aluminos_shell_v1_stopped(view) } != 0 {
            unsafe {
                aluminos_shell_v1_forget_stopped(view);
            }
            owner.state(|s| {
                s.browser_frames
                    .get_mut(&parent)
                    .unwrap()
                    .retiring
                    .remove(&view)
            });
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_derpbird_download_action(
    name: *const u8, len: usize, status: u8, resumable: bool,
    context: *mut c_void, apply: extern "C" fn(*mut c_void, u8),
) -> bool {
    use derpbird_core::downloads::{self, Action, DownloadSink, Status};
    struct Sink(*mut c_void, extern "C" fn(*mut c_void, u8));
    impl DownloadSink for Sink {
        fn apply(&mut self, action: Action) { (self.1)(self.0, action as u8); }
    }
    if name.is_null() || len > 6 { return false; }
    // SAFETY: the frontend lends the action and sink until this synchronous dispatch returns.
    let Ok(name) = core::str::from_utf8(unsafe { slice::from_raw_parts(name,len) }) else { return false };
    let state = match status {
        0 => Status::Active, 1 => Status::Paused, 2 => Status::Completed,
        3 => Status::Canceled, 4 => Status::Failed, _ => return false,
    };
    downloads::dispatch(name, state, resumable, &mut Sink(context,apply))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_derpbird_open_download_exe(path: *const u8, len: usize) -> bool {
    if path.is_null() || len == 0 || len > 4096 {
        return false;
    }
    // SAFETY: the frontend lends the UTF-8 download path until this synchronous dispatch returns.
    let bytes = unsafe { slice::from_raw_parts(path, len) };
    let Ok(s) = core::str::from_utf8(bytes) else {
        return false;
    };
    if !s.starts_with("/home/browser/Downloads/")
        || s.split('/').any(|seg| seg == "..")
        || !s.len().checked_sub(4).is_some_and(|i| s[i..].eq_ignore_ascii_case(".exe"))
    {
        return false;
    }
    crate::win64_runtime::launch(bytes)
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_derpbird_save_secret(context: *mut c_void, apply: extern "C" fn(*mut c_void, u8) -> bool) -> bool {
    use derpbird_core::secrets::{save, SecretStore};
    struct Store(*mut c_void, extern "C" fn(*mut c_void, u8) -> bool);
    impl Store {
        fn step(&mut self, step: u8) -> Result<(), ()> {
            (self.1)(self.0, step).then_some(()).ok_or(())
        }
    }
    impl SecretStore for Store {
        type Error = ();
        fn prepare(&mut self) -> Result<(), ()> { self.step(0) }
        fn encrypt(&mut self) -> Result<(), ()> { self.step(1) }
        fn publish(&mut self) -> Result<(), ()> { self.step(2) }
        fn abandon(&mut self) -> Result<(), ()> { self.step(3) }
    }
    save(&mut Store(context, apply)).is_ok()
}
