//! Owner-only shell bridge. Scalars cross ordinary native calls, never a protocol.
use crate::browser_owner::shell_owner;
use aluminos_desktop::native_abi_ffi::*;
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_input_method_v1() -> u8 {
    let owner = shell_owner();
    let _mask = owner.enter_native();
    owner.with_interaction(|i| match i.input_method() {
        aluminos_interaction::InputMethod::Latin => 0,
        aluminos_interaction::InputMethod::PinyinTest => 1,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_select_input_method_v1(method: u8) -> bool {
    use aluminos_interaction::InputMethod;
    let method = match method { 0 => InputMethod::Latin, 1 => InputMethod::PinyinTest, _ => return false };
    let owner = shell_owner();
    let _mask = owner.enter_native();
    owner.with_interaction(|i| i.select_idle_input_method(method))
}

#[repr(C)]
pub struct NoticeState { revision: u64, toast: u64, quiet: u32 }
#[repr(C)]
pub struct NoticeEntry { id: u64, kind: u32 }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_notice_state_v1(online: bool) -> NoticeState {
    let owner = shell_owner();
    let _mask = owner.enter_native();
    let now = aluminos_executor::NativeServices::now_ms(owner);
    owner.with_interaction(|interaction| {
        let notices = interaction.notifications();
        notices.observe_network(online, now);
        NoticeState { revision: notices.revision(), toast: notices.toast().unwrap_or(0), quiet: notices.quiet() as u32 }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_notice_entry_v1(index: u32) -> NoticeEntry {
    use aluminos_interaction::SystemNotice;
    let owner = shell_owner();
    let _mask = owner.enter_native();
    owner.with_interaction(|interaction| interaction.notifications().entries().nth(index as usize)
        .map_or(NoticeEntry { id: 0, kind: 0 }, |(id, event)| NoticeEntry {
            id, kind: match event { SystemNotice::NetworkConnected => 1, SystemNotice::NetworkDisconnected => 2 },
        }))
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_notice_edit_v1(op: u32, id: u64) -> bool {
    let owner = shell_owner();
    let _mask = owner.enter_native();
    owner.with_interaction(|interaction| {
        let notices = interaction.notifications();
        match op {
            0 => notices.dismiss(id),
            1 => { notices.toggle_quiet(); true }
            2 => { notices.clear(); true }
            _ => false,
        }
    })
}

#[repr(C)]
pub struct ClipboardAnchor { x: i32, y: i32, pending: u32 }

fn anchor(kind:u32, point:Option<aluminos_scene::Point>)->ClipboardAnchor {
    if let Some(p)=point {nsa_anchor(kind,p.x,p.y);}
    let a=nsa_take_anchor(kind);
    ClipboardAnchor{x:a.bounds.x,y:a.bounds.y,pending:u32::from(a.kind!=0)}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_take_launcher_anchor_v1() -> ClipboardAnchor {
    anchor(LAUNCHER,shell_owner().state(|s|s.desktop.take_launcher_anchor()))
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_take_clipboard_anchor_v1() -> ClipboardAnchor {
    anchor(CLIPBOARD,shell_owner().state(|s|s.desktop.take_clipboard_anchor()))
}

#[repr(C)]
pub struct ClipboardPreview {
    id: u64,
    length: u32,
    text: [u8; 400],
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_clipboard_preview_v1(index: u32) -> ClipboardPreview {
    let owner = shell_owner();
    let _mask = owner.enter_native();
    let mut result = ClipboardPreview { id: 0, length: 0, text: [0; 400] };
    if let Some((id, preview)) = owner.with_interaction(|i| i.clipboard().history_preview(index as usize)) {
        result.id = id;
        result.length = preview.len() as u32;
        result.text[..preview.len()].copy_from_slice(preview.as_bytes());
    }
    result
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_clipboard_restore_v1(id: u64) -> bool {
    let owner = shell_owner();
    let _mask = owner.enter_native();
    owner.with_interaction(|i| i.clipboard().restore_history(id))
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct WifiNetwork {
    ssid: [u8; 32],
    length: u8,
    bssid: [u8; 6],
    channel: u8,
    personal: u8,
    connected: u8,
}
pub(crate) struct WifiRequest {
    pub bssid: [u8; 6],
    pub profile: aluminos_network::wifi::PersonalProfile,
}
static WIFI_REQUEST: crate::local_lock::LocalLock<Option<WifiRequest>> = crate::local_lock::LocalLock::new(None);
pub(crate) fn take_wifi_request() -> Option<WifiRequest> {
    WIFI_REQUEST.with(|slot| {
        let request=slot.take()?;
        (nsa_wifi_take()==nsa_link_id(&request.bssid)).then_some(request)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_wifi_connect_v1(generation: u64, index: u32, password: *const u8, length: usize) -> u32 {
    shell_owner().assert_owner();
    if password.is_null() || !(8..=64).contains(&length) { return 0; }
    // The shell binding lends a live immutable UTF-8 string for this call.
    let password = unsafe { core::slice::from_raw_parts(password, length) };
    connect_wifi(generation, index, password)
}

fn connect_wifi(generation: u64, index: u32, password: &[u8]) -> u32 {
    let Some(net) = wifi_entry(generation, index) else { return 0 };
    if net.personal == 0 { return 0; }
    let Ok(profile) = aluminos_network::wifi::PersonalProfile::new(&net.ssid[..usize::from(net.length)], password) else { return 0 };
    let queued = WIFI_REQUEST.with(|request| {
        if !nsa_wifi_connect(generation,&net.bssid,net.personal!=0,true) { return 0; }
        *request = Some(WifiRequest { bssid: net.bssid, profile });
        1
    });
    if queued != 0 {
        drop(AUTOCONNECT_PROFILE.with(Option::take));
    }
    queued
}

static AUTOCONNECT_PROFILE: crate::local_lock::LocalLock<Option<aluminos_network::wifi::PersonalProfile>> =
    crate::local_lock::LocalLock::new(None);

fn try_dispatch_autoconnect(start:bool) {
    AUTOCONNECT_PROFILE.with(|slot| {
        let Some(profile)=slot.as_ref() else {return;};
        let bssid=WIFI_NETWORKS.with(|scan|scan.networks.iter().find(|net|
            net.personal!=0 && &net.ssid[..usize::from(net.length)]==profile.ssid()).map(|net|net.bssid));
        WIFI_REQUEST.with(|request| {
            if nsa_autoconnect(start,bssid.as_ref().map_or(&[],|b|b.as_slice())) {
                *request=Some(WifiRequest{bssid:bssid.unwrap(),profile:slot.take().unwrap()});
            } else if nsa_shell().auto_retries==0 { *slot=None; }
        });
    });
}

pub(crate) fn autoconnect(profile: aluminos_network::wifi::PersonalProfile) {
    AUTOCONNECT_PROFILE.with(|slot| *slot=Some(profile));
    try_dispatch_autoconnect(true);
}

pub(crate) fn publish_network_lease(address: Option<[u8; 4]>, wifi: bool) {
    nsa_network(address.is_some(),address.map_or(0,u32::from_be_bytes),wifi);
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_network_lease_v1() -> u64 { nsa_shell().network }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_link_v1() -> u64 { nsa_shell().wifi_link }

pub(crate) fn publish_wifi_link(bssid: Option<[u8; 6]>) {
    nsa_wifi_link(bssid.as_ref().map_or(&[],|b|b.as_slice()));
    if bssid.is_some() {drop(AUTOCONNECT_PROFILE.with(Option::take));}
}

struct WifiScan {
    generation: u64,
    networks: alloc::vec::Vec<WifiNetwork>,
}
static WIFI_NETWORKS: crate::local_lock::LocalLock<WifiScan> =
    crate::local_lock::LocalLock::new(WifiScan { generation: 0, networks: alloc::vec::Vec::new() });

pub fn publish_wifi_scan(networks: &[aluminos_iwlwifi::station::Bss]) {
    let entries = networks.iter().map(|bss| {
        let name = bss.ssid();
        let mut ssid = [0; 32];
        ssid[..name.len()].copy_from_slice(name);
        WifiNetwork { ssid, length: name.len() as u8, bssid: bss.bssid,
            channel: bss.channel, personal: u8::from(bss.wpa2_psk), connected: 0 }
    }).collect();
    drop(WIFI_NETWORKS.with(|scan| {
        scan.generation = nsa_wifi_results();
        core::mem::replace(&mut scan.networks, entries)
    }));
    try_dispatch_autoconnect(false);
}

pub(crate) fn take_wifi_scan() -> bool { nsa_wifi_scan(true) }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_scan_v1() -> bool { nsa_wifi_scan(false) }

fn wifi_entry(generation: u64, index: u32) -> Option<WifiNetwork> {
    WIFI_NETWORKS.with(|scan| {
        if scan.generation != generation { return None; }
        scan.networks.get(index as usize).copied()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_generation_v1() -> u64 {
    WIFI_NETWORKS.with(|scan| scan.generation)
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_count_v1() -> i32 {
    shell_owner().assert_owner();
    WIFI_NETWORKS.with(|scan| if scan.generation == 0 { -1 } else { scan.networks.len() as i32 })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_network_v1(generation: u64, index: u32) -> WifiNetwork {
    shell_owner().assert_owner();
    let Some(mut net) = wifi_entry(generation, index) else { return WifiNetwork::default(); };
    net.connected = u8::from(nsa_shell().wifi_link == nsa_link_id(&net.bssid));
    net
}

#[repr(C)]
pub struct ShellPower {
    flags: i32,
    percent: i32,
    ac: i32,
    minutes: i32,
    profile: u8,
    rate_mw: i32,
}

fn battery_minutes(power: aluminos_native_services::PowerReading) -> i32 {
    let Some(rem)=power.battery_remaining_mwh else {return 0;};
    nsa_battery_minutes(power.battery_flags.unwrap_or(0),power.battery_rate_mw.unwrap_or(0),
        rem,power.battery_full_mwh.unwrap_or(0))
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_power_v1() -> ShellPower {
    let power = crate::acpi_guest::cached_power();
    ShellPower {
        flags: power.and_then(|p|p.battery_flags).map_or(-1, |n|(n & 7) as i32),
        percent: power.and_then(|p|p.battery_percent).map_or(-1, i32::from),
        ac: power.and_then(|p|p.ac_online).map_or(-1, i32::from),
        minutes: power.map_or(0, battery_minutes),
        profile: crate::system_power::power_profile(),
        rate_mw: power.and_then(|p|p.battery_rate_mw).and_then(|n| i32::try_from(n).ok()).unwrap_or(-1),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_set_power_profile_v1(profile: u8) -> bool {
    crate::system_power::set_power_profile(profile)
}

#[repr(C)]
pub struct ShellResources {
    ram: u64, free: u64, heap: u64, heap_capacity: u64,
    ext4_read: u64, ext4_written: u64, nvme_read: u64, nvme_written: u64,
    vram: u64, vram_free: u64, cpu_mask: u64, gt_mhz: u32, temperature_dk: u32,
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_resources_v1() -> ShellResources {
    let source = shell_owner().system_resources();
    ShellResources {
        ram: source.managed_ram_bytes, free: source.free_ram_bytes,
        heap: source.heap_used_bytes as u64, heap_capacity: source.heap_capacity_bytes as u64,
        ext4_read: source.ext4.read, ext4_written: source.ext4.written,
        nvme_read: source.nvme.read, nvme_written: source.nvme.written,
        vram: source.dedicated_vram.map_or(0, |v| v.managed_bytes),
        vram_free: source.dedicated_vram.map_or(0, |v| v.free_bytes),
        gt_mhz: source.intel_gt_clock.map_or(0, |v| v.actual_mhz),
        temperature_dk: source.firmware_power.and_then(|v| v.hottest_zone_decikelvin).unwrap_or(0),
        cpu_mask: crate::smp_runtime::ready_mask(),
    }
}

#[repr(C)]
pub struct ShellCpuTime { observed_ns: u64, idle_ns: u64 }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_cpu_time_v1(cpu: u32) -> ShellCpuTime {
    shell_owner().cpu_time(cpu as usize).map_or(ShellCpuTime { observed_ns: 0, idle_ns: 0 },
        |t| ShellCpuTime { observed_ns: t.observed_ns, idle_ns: t.idle_ns })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_can_reboot_v1() -> bool { crate::system_power::can_reboot() }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_request_reboot_v1() -> bool { crate::system_power::request_reboot() }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_request_shutdown_v1() {
    crate::system_power::request_shutdown();
}

#[repr(C)]
pub struct ShellMixer { available: u8, level: u8, muted: u8, brightness_percent: u8, volume_gen: u32, brightness_gen: u32 }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_mixer_v1() -> ShellMixer {
    let available = crate::native_hda::aluminos_hda_v1_home() >= 0
        || crate::native_usb_audio::aluminos_usb_audio_v1_home() >= 0
        || crate::native_virtio_audio::aluminos_virtio_audio_v1_home() >= 0;
    let (level, muted) = crate::audio_session::OUTPUT_VOLUME.setting();
    ShellMixer {
        available: u8::from(available),
        level,
        muted: u8::from(muted),
        brightness_percent: crate::intel::intel_backlight::percent(),
        volume_gen: crate::audio_session::OUTPUT_VOLUME.generation(),
        brightness_gen: crate::intel::intel_backlight::generation(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_mixer_set_v1(mute: bool, value: u8) -> bool {
    if aluminos_shell_mixer_v1().available == 0 { return false; }
    let volume = &crate::audio_session::OUTPUT_VOLUME;
    if !mute {
        return volume.set_level(value);
    }
    if value > 1 { return false; }
    volume.set_muted(value != 0);
    true
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {pub revision:u64,pub focused:u64,pub output_width:u32,pub output_height:u32,pub count:u32,pub output_count:u32,pub viewport_revision:u64}
#[repr(C)]
#[derive(Default)]
pub struct Window {pub id:u64,pub view:u64,pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub application:u32,pub closing:u32,pub workspace:u32,pub tab_index:u32,pub third_slot_plus_one:u32,pub hidden:u32,pub can_maximize:u32,pub maximized:u32,pub group:u64,pub active:u64,pub header_request:u64,pub header_width:u32,pub header_height:u32,pub output:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_snapshot_v1()->Snapshot {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{let o=s.output_info();
 let focused=s.window_registry.live().find(|(_,_,w,_,_)|Some(*w)==s.desktop.focused()).map_or(0,|(a,_,_,_,_)|a.0);
 Snapshot{revision:s.shell_revision,focused,output_width:o.width(),output_height:o.height(),count:s.window_registry.live().count() as u32,output_count:s.desktop.output_layout().outputs().len() as u32,viewport_revision:s.shell_viewport_revision}})
}
#[repr(C)]
#[derive(Default)]
pub struct Output {pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub workspace:u32,pub workspace_count:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_output_v1(index:u32)->Output {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|s.desktop.output_layout().outputs().get(index as usize).map_or_else(Output::default,|r|Output{x:r.x,y:r.y,width:r.width,height:r.height,workspace:u32::from(s.desktop.active_workspace(index as usize)),workspace_count:u32::from(s.desktop.workspace_count(index as usize))}))
}
#[repr(C)]
#[derive(Default)]
pub struct DisplayOutput {pub id:u64,pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub refresh_millihz:u32,pub reserved:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_display_v1(index:u32)->DisplayOutput {
 let owner=shell_owner();owner.assert_owner();
 let geometry=aluminos_shell_output_v1(index);
 if geometry.width==0 || geometry.height==0 {return DisplayOutput::default();}
 let (id,refresh_millihz)=owner.output_timing(index as usize).unwrap_or((0,0));
 DisplayOutput{id,x:geometry.x,y:geometry.y,width:geometry.width,height:geometry.height,refresh_millihz,reserved:0}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_refresh_option_v1(output:u32, option:u32)->u32 {
    nsa_refresh_option(output as usize,option as usize)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_refresh_select_v1(output:u32,rate:u32)->u32 {
    if !nsa_refresh_select(output as usize,rate) {return 0;}
    let request=nsa_shell().refresh_request;
    let ok=shell_owner().request_refresh(output as usize,rate);
    // Completion is asynchronous. Only commit the observed hardware rate.
    if request!=0 {nsa_refresh_finish(request,false);}
    u32::from(ok)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_window_v1(index:u32)->Window {
 // Creation order is stable across compositor focus/stack changes. A sequence
 // of owner reads cannot skip/duplicate clients when a native drag raises one.
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{
  let Some((id,view,w,role,closing))=s.window_registry.live().nth(index as usize) else{return Window::default();};
  let Some(b)=s.desktop.bounds(w) else{return Window::default();};
  let application=u32::from(role==aluminos_desktop::shell::WindowRole::Application);
  let application=s.sdl_windows.application(w).map(u32::from).unwrap_or(application);
  let Some(group) = s.desktop.window_group(w) else {return Window::default();};
  let active=s.window_registry.live().find(|(_,_,candidate,_,_)|*candidate==group.active()).map_or(0,|(app,_,_,_,_)|app.0);
  let tab_index=group.tabs().iter().position(|tab|*tab==w).unwrap_or_default() as u32;
  let (header_request, header_bounds) = s.header_target(view.0).unwrap_or((0, b));
  Window{output:s.desktop.output_layout().for_rect(b) as u32,header_request,header_width:header_bounds.width,header_height:header_bounds.height,id:id.0,view:view.0,x:b.x,y:b.y,width:b.width,height:b.height,application,closing:u32::from(closing),workspace:u32::from(s.desktop.window_workspace(w).unwrap_or(1)),group:group.id.0,active,tab_index,can_maximize:u32::from(s.desktop.can_maximize(w)),maximized:u32::from(s.desktop.is_maximized(w)),hidden:u32::from(group.hidden),third_slot_plus_one:group.third.map_or(0, |slot| u32::from(slot)+1)}
 })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_request_sdl_close_v1(id:u64)->u32 {
    {
        let owner=shell_owner();
        owner.assert_owner();
        owner.state(|s|{
            let Some(window)=s.window_registry.window(aluminos_desktop::shell::AppWindowId(id)) else{return 0;};
            let Some(native)=s.sdl_windows.native_id(window) else{return 0;};
            crate::desktop_window::request_close(native);
            1
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_group_tab_v1(group:u64, member:u64, detach:bool)->u32 {
    let owner = shell_owner();
    owner.assert_owner();
    let focused = owner.state(|s| {
        let w=s.window_registry.window(aluminos_desktop::shell::AppWindowId(member))?;
        if s.desktop.window_group(w)?.id.0 != group {return None;}
        let revision=s.shell_revision.checked_add(1)?;
        if detach {s.desktop.detach_group_tab(w)} else {s.desktop.select_group_tab(w)}.ok()?;
        s.shell_revision=revision;
        Some(w)
    });
    let Some(w)=focused else {return 0;};
    owner.shell_focus_view(w);
    1
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_show_desktop_v1(revision: u64, output: u32) -> bool {
    let owner = shell_owner();
    owner.assert_owner();
    let result = owner.state(|s| {
        if revision != s.shell_revision { return None; }
        let next = revision.checked_add(1)?;
        s.desktop.toggle_show_desktop(output as usize).ok()?;
        s.shell_revision = next;
        Some(s.desktop.focused())
    });
    let Some(focus) = result else { return false; };
    owner.workspace_focus(focus);
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_maximize_v1(revision: u64, id: u64, maximize: bool) -> bool {
    let owner = shell_owner();
    owner.assert_owner();
    let resize = owner.state(|s| {
        if revision != s.shell_revision { return None; }
        s.request_maximize(id, maximize, |bytes| owner.ensure_heap(bytes))
    });
    let Some((window, generation, width, height)) = resize else { return false; };
    if generation != 0 { owner.shell_resize_view(window, generation, width, height); }
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_task_action_v1(revision: u64, id: u64, minimize: bool) -> bool {
    let owner = shell_owner();
    owner.assert_owner();
    let result = owner.state(|s| {
        if revision != s.shell_revision { return None; }
        let next = revision.checked_add(1)?;
        let window = s.window_registry.live().find_map(|(app, _, window, _, closing)| {
            if closing { return None; }
            let matches = if minimize {
                s.desktop.window_group(window).is_some_and(|g| g.id.0 == id && g.active() == window)
            } else { app.0 == id };
            matches.then_some(window)
        })?;
        if minimize {
            s.desktop.minimize_group(window).ok()?;
            s.shell_revision = next;
        } else {
            let group = s.desktop.window_group(window)?;
            let output = s.desktop.output_layout().for_rect(s.desktop.bounds(group.active())?);
            let slot = s.desktop.window_workspace(window)?;
            if s.desktop.active_workspace(output) == slot {
                s.desktop.select_group_tab(window).ok()?;
                s.shell_revision = next;
            } else {
                use aluminos_desktop::DesktopCommand;
                s.desktop.apply_batch(1, &mut s.shell_revision, revision, &[
                    DesktopCommand::Switch { output, slot },
                    DesktopCommand::Select(window),
                ]).ok()?;
            }
        }
        Some(s.desktop.focused())
    });
    let Some(focus) = result else { return false; };
    owner.workspace_focus(focus);
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_opening_v1(output: u32, slot: u8) -> u8 {
    use aluminos_desktop::tiling::Opening;
    shell_owner().state(|s| match s.desktop.workspace_opening(output as usize, slot) {
        Opening::Floating => 0, Opening::Full => 1, Opening::Thirds => 2,
    })
}

/// # Safety
/// A non-null buffer holds at least capacity writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_workspace_text_v1(output: u32, slot: u8, wallpaper: bool, buf: *mut u8, capacity: usize) -> usize {
    let owner = shell_owner();
    owner.assert_owner();
    owner.state(|s| {
        let value = if wallpaper { s.desktop.workspace_wallpaper(output as usize, slot) }
            else { s.desktop.workspace_name(output as usize, slot) };
        let Some(name) = value else { return 0 };
        if !buf.is_null() && capacity >= name.len() {
            // SAFETY: the documented caller buffer does not alias the desktop-owned name.
            unsafe { core::ptr::copy_nonoverlapping(name.as_ptr(), buf, name.len()) };
        }
        name.len()
    })
}

/// # Safety
/// A non-null buffer holds at least capacity writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_window_title_v1(id: u64, buf: *mut u8, capacity: usize) -> usize {
    let owner = shell_owner();
    owner.assert_owner();
    owner.state(|s| {
        let Some((_, _, w, _, _)) = s.window_registry.live().find(|(app, _, _, _, _)| app.0 == id) else {
            return 0;
        };
        let Some(title) = s.sdl_windows.title(w) else { return 0 };
        if !buf.is_null() && capacity >= title.len() {
            // SAFETY: the documented caller buffer does not alias the desktop-owned title.
            unsafe { core::ptr::copy_nonoverlapping(title.as_ptr(), buf, title.len()) };
        }
        title.len()
    })
}

#[repr(C)]
pub struct WorkspaceCommand { output: u32, kind: u8, slot: u8, mode: u8, group: u64, text: *const u8, length: usize }

/// # Safety
/// Caller lends a readable array of count commands for this synchronous invocation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_workspace_batch_v1(version: u32, expected: u64,
    ptr: *const WorkspaceCommand, count: usize) -> bool {
    use aluminos_desktop::{DesktopCommand, tiling::Opening};
    if ptr.is_null() || !(1..=128).contains(&count) { return false; }
    // SAFETY: size validated above, pointer lifetime and alignment guaranteed by caller.
    let input = unsafe { core::slice::from_raw_parts(ptr, count) };
    let mut commands = alloc::vec::Vec::new();
    if commands.try_reserve_exact(count).is_err() { return false; }
    for raw in input {
        let output = raw.output as usize;
        let slot = raw.slot;
        commands.push(match raw.kind {
            0 => DesktopCommand::Switch { output, slot },
            1 => {
                let value = match raw.mode { 0 => Opening::Floating, 1 => Opening::Full, 2 => Opening::Thirds, _ => return false };
                DesktopCommand::Opening { output, slot, value }
            }
            4 | 5 => {
                if raw.text.is_null() || raw.length == 0 || raw.length > 1024 * 1024 { return false; }
                // SAFETY: command strings are borrowed from the caller for the entire synchronous batch.
                let bytes = unsafe { core::slice::from_raw_parts(raw.text, raw.length) };
                let Ok(name) = core::str::from_utf8(bytes) else { return false };
                if raw.kind == 4 { DesktopCommand::Rename { output, slot, name } }
                else { DesktopCommand::Wallpaper { output, slot, image: name } }
            }
            2 => DesktopCommand::ShowDesktop { output },
            3 => DesktopCommand::Transfer { group: aluminos_desktop::groups::GroupId(raw.group), output, slot },
            6 => DesktopCommand::UiScale { percent: u32::try_from(raw.group).unwrap_or(100) },
            _ => return false,
        });
    }
    let owner = shell_owner();
    owner.assert_owner();
    let result = owner.state(|s| {
        let before = s.desktop.focused();
        let scale_before = s.desktop.ui_scale_percent();
        s.desktop.apply_batch(version, &mut s.shell_revision, expected, &commands).ok()?;
        let resizes = if s.desktop.ui_scale_percent() != scale_before {
            crate::desktop_window::set_ui_scale_percent(s.desktop.ui_scale_percent());
            s.reflow_ui_scale()?
        } else {
            alloc::vec::Vec::new()
        };
        Some((before, s.desktop.focused(), resizes))
    });
    let Some((before, after, resizes)) = result else { return false };
    if before != after { owner.workspace_focus(after); }
    for (window, generation, width, height) in resizes {
        owner.shell_resize_view(window, generation, width, height);
    }
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_set_opening_v1(revision: u64, output: u32, slot: u8, value: u8) -> bool {
    use aluminos_desktop::tiling::Opening;
    let opening = match value { 0 => Opening::Floating, 1 => Opening::Full, 2 => Opening::Thirds, _ => return false };
    let owner = shell_owner();
    owner.assert_owner();
    owner.state(|s| {
        if revision != s.shell_revision { return false; }
        let Some(next) = revision.checked_add(1) else { return false; };
        let slot = if slot == 0 { s.desktop.active_workspace(output as usize) } else { slot };
        if s.desktop.set_workspace_opening(output as usize, slot, opening).is_err() { return false; }
        s.shell_revision = next;
        true
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_switch_workspace_v1(revision:u64, output:u32, target:u8)->u32 {
    let owner = shell_owner();
    owner.assert_owner();
    let result = owner.state(|s| {
        if revision != s.shell_revision { return None; }
        let next = revision.checked_add(1)?;
        s.desktop.switch_workspace(output as usize, target).ok()?;
        s.shell_revision = next;
        Some(s.desktop.focused())
    });
    let Some(focus) = result else { return 0 };
    owner.workspace_focus(focus);
    1
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_focus_v1(id:u64)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let window=owner.state(|s|{let (_,_,w,_,_)=s.window_registry.live().find(|(app,_,_,_,closing)|app.0==id && !closing)?;
 s.desktop.focus_window(w).ok()?;s.shell_revision=s.shell_revision.checked_add(1)?;Some(w)});
 if let Some(window)=window {owner.shell_focus_view(window);1}else{0}

}
use crate::derpl_bridge::eco::{self, EcoAction, EcoOutputInfo, EcoStatus, EcoWindowInfo, ShellBytes, Surface};
use alloc::vec::Vec;
use crate::browser_input::Command as ShellCommand;

const INTER_REGULAR: &[u8] = include_bytes!("../../resources/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../../resources/fonts/Inter-Medium.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../../resources/fonts/Inter-SemiBold.ttf");
const INTER_BOLD: &[u8] = include_bytes!("../../resources/fonts/Inter-Bold.ttf");
const WALLPAPER_FOREST: &[u8] = include_bytes!("../../resources/wallpapers/forest.webp");
const ICON_DERPBIRD: &[u8] = include_bytes!("../../resources/icons/derpbird.svg");

const LAUNCHER: u32 = 1;
const SYSTEM: u32 = 3;
const NETWORK: u32 = 4;
const CLIPBOARD: u32 = 6;
const AUDIO_OSD: u32 = 9;
const TOAST: u32 = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Decoration {
    view: u64,
    request: u64,
    info: EcoWindowInfo,
}

impl Decoration {
    fn read(index: u32, focused: u64) -> Option<Self> {
        let w = aluminos_shell_window_v1(index);
        if w.id == 0 { return None; }
        let mut info = EcoWindowInfo {
            id: w.id, view: w.view, group: w.group, tab_index: w.tab_index, output: w.output,
            focused: u32::from(w.id == focused), active: w.active, closing: w.closing,
            application: match w.application { 0 => 1, 1 => 2, other => other }, header_w: w.header_width, header_h: w.header_height,
            maximized: w.maximized, can_maximize: w.can_maximize,
            title: [0; 96], title_len: 0,
        };
        shell_owner().state(|s| {
            if let Some(window) = s.window_for_view(w.view)
                && let Some(id) = s.sdl_windows.native_id(window)
            {
                info.title_len=nsa_read_edit(nsa_runtime().provider,id,false,true,&mut info.title) as u32;
            }
        });
        let view = if w.closing == 0 { aluminos_shell_decoration_v1(w.id) } else { 0 };
        Some(Self { view, request: w.header_request, info })
    }
}

#[derive(Default)]
struct Popup {
    view: u64,
    kind: u32,
    output: u32,
    password: Option<WifiPassword>,
}

struct WifiPassword {
    generation: u64,
    index: u32,
    bytes: [u8; 64],
    len: usize,
}

impl Drop for WifiPassword {
    fn drop(&mut self) {
        self.bytes.fill(0);
        core::hint::black_box(&mut self.bytes);
    }
}

#[derive(Default)]
struct DesktopShell {
    snapshot: Option<Snapshot>,
    outputs: Vec<EcoOutputInfo>,
    windows: Vec<Decoration>,
    next_windows: Vec<Decoration>,
    status: EcoStatus,
    popup: Popup,
    menu_changed: bool,
    wifi: Option<u64>,
    clipboard: Option<u64>,
    date: i64,
    hovering_panel: bool,
}

// The owner is the only caller. Unlike LocalLock, this guard leaves IRQs
// enabled during rasterization, FreeType calls and compositor publication.
static SHELL: spin::Once<spin::Mutex<DesktopShell>> = spin::Once::new();

// Called on the browser owner between dispatches, including during editor
// lookup under owner.state(). Never re-enter the compositor from this query.
pub(crate) fn owns_view(view: u64) -> bool {
    view == 2 || view > 2 && SHELL.get().is_some_and(|shell| {
        let shell = shell.lock();
        view == shell.popup.view || shell.windows.iter().any(|w| w.view == view)
    })
}

fn publish_output(index:u32, o:&Output) {
    let owner=shell_owner();
    let i=index as usize;
    let (id,refresh)=owner.output_timing(i).unwrap_or_default();
    let old=nsa_output(i);
    let next=NsaOutput{id,refresh,workspace:o.workspace,count:o.workspace_count,
        bounds:NsaRect{x:o.x,y:o.y,width:o.width,height:o.height},..old};
    if old!=next {
        if old.refresh!=refresh && nsa_refresh_select(i,refresh) {
            nsa_refresh_finish(nsa_shell().refresh_request,true);
        }
        if nsa_display(i,next) {
            let rates=owner.refresh_choices(i).iter().copied().map(u64::from).collect::<Vec<_>>();
            nsa_refresh_choices(i,&rates);
        }
    }
}

pub fn start() {
    let owner = shell_owner();
    owner.assert_owner();
    owner.attach_shell(2);
    let scale=owner.state(|s|s.desktop.ui_scale_percent());
    assert!(nsa_settings(nsa_shell().revision,1,scale));
    for i in 0..aluminos_shell_snapshot_v1().output_count {
        let d = aluminos_shell_display_v1(i);
        publish_output(i,&aluminos_shell_output_v1(i));
        crate::application_runtime::log_line(format_args!(
            "AluminOS: shell-display index={i} id={} x={} y={} width={} height={} refresh-millihz={}",
            d.id, d.x, d.y, d.width, d.height, d.refresh_millihz));
    }
    crate::application_runtime::log_line(format_args!("AluminOS: desktop-config scale=1.00 wallpaper=forest.webp"));
    assert!(eco::supply(ShellBytes::Init(INTER_REGULAR)), "DerpL desktop init");
    assert!(eco::supply(ShellBytes::Font(1, INTER_MEDIUM)));
    assert!(eco::supply(ShellBytes::Font(2, INTER_SEMIBOLD)));
    assert!(eco::supply(ShellBytes::Font(3, INTER_BOLD)));
    assert!(eco::supply(ShellBytes::Font(4, aluminos_font::EMBEDDED_FONT)));
    assert!(eco::supply(ShellBytes::Wallpaper(WALLPAPER_FOREST)));
    assert!(eco::supply(ShellBytes::AppIcon(1, ICON_DERPBIRD)));
    let mut shell = DesktopShell::default();
    assert!(shell.refresh(2), "DerpL desktop first frame");
    SHELL.call_once(|| spin::Mutex::new(shell));
    crate::browser_guest::native_failure(format_args!("shell-start status=0"));
}


pub fn tick() {

    let owner = shell_owner();
    let mut shell = SHELL.get().expect("desktop started").lock();
    if owner.application_time() >= nsa_shell().next_poll || owner.state(|s| Some(s.shell_revision) != shell.snapshot.map(|v| v.revision)) {
        shell.refresh(0);
    }
}

impl DesktopShell {
    fn close_menu(&mut self) {
        if self.popup.view == 0 { return; }
        eco::close_menu();
        nsa_menu(0,0,0);
        aluminos_shell_popup_close_v1(self.popup.view);
        self.popup = Popup::default();
        self.menu_changed = true;
    }

    fn open_menu(&mut self, kind: u32, task: u64, x: i32, y: i32) {
        let (output, scale) = shell_owner().state(|s| (
            s.desktop.output_layout().nearest(aluminos_scene::Point { x, y }).0,
            s.desktop.ui_scale_percent(),
        ));
        let out = aluminos_shell_output_v1(output as u32);
        // SAFETY: the owner measures the menu after releasing the desktop borrow.
        let extent = unsafe { eco::popup_size(kind, scale) };
        let width = ((extent >> 32) as u32).min(out.width);
        let height = (extent as u32).min(out.height);
        if width == 0 || height == 0 { return; }
        self.close_menu();
        let view = if matches!(kind, AUDIO_OSD | TOAST) {
            let r=nsa_menu_bounds(output,kind,width,height);
            aluminos_shell_overlay_v1(r.x,r.y,r.width,r.height,false)
        } else {
            aluminos_shell_popup_v1(2, x, y, width, height)
        };
        if view == 0 { crate::application_runtime::log_line(format_args!("AluminOS: menu unavailable kind={kind}")); return; }
        if !eco::open_menu(kind, view, task) || aluminos_shell_popup_ready_v1(view) == 0 {
            eco::close_menu();
            aluminos_shell_popup_close_v1(view);
            return;
        }
        assert!(nsa_menu(view,kind,shell_owner().application_time()));
        if crate::browser_diagnostics::verbose_diagnostics() {
            crate::application_runtime::log_line(format_args!("AluminOS: shell-menu view={view} kind={kind} width={width} height={height}"));
        }
        self.popup = Popup {view,kind,output:output as u32,password:None};
        self.menu_changed = true;
    }

    fn sync_menu(&mut self, now: u64, mixer: &ShellMixer, toast: u64) {
        let alive=self.popup.view!=0 && aluminos_shell_popup_alive_v1(self.popup.view)!=0;
        let next=nsa_sync_menu(now,alive,mixer.volume_gen,toast);
        if self.popup.view!=nsa_shell().popup {self.close_menu();}
        if next!=0 {
            let out=aluminos_shell_output_v1(aluminos_shell_pointer_output_v1());
            self.open_menu(next,0,out.x,out.y);
        }
        for (kind, anchor) in [(LAUNCHER, aluminos_shell_take_launcher_anchor_v1()),
                               (CLIPBOARD, aluminos_shell_take_clipboard_anchor_v1())] {
            if anchor.pending != 0 { self.open_menu(kind, 0, anchor.x, anchor.y); }
        }
    }

    fn sample_resources(&mut self, now: u64) -> bool {
        if now<nsa_shell().resources_at {return false;}
        let r = aluminos_shell_resources_v1();
        let mut total = (0u64, 0u64);
        let mut mask = r.cpu_mask;
        while mask != 0 {
            let t = aluminos_shell_cpu_time_v1(mask.trailing_zeros());
            mask &= mask - 1;
            total.0 = total.0.saturating_add(t.observed_ns);
            total.1 = total.1.saturating_add(t.idle_ns);
        }
        nsa_sample(now,total.0,total.1,r.ram,r.free)
    }

    fn sync_lists(&mut self, clipboard: u64) -> bool {
        let mut changed = false;
        let generation = aluminos_shell_wifi_generation_v1();
        if self.popup.password.as_ref().is_some_and(|p| p.generation != generation) {
            self.popup.password = None;
        }
        if let Some(p) = &self.popup.password {
            // DerpL only receives the masked prompt, never the passphrase.
            if self.menu_changed {
                let masked = alloc::format!("Password: {}  Enter to join", "*".repeat(p.len));
                eco::supply(ShellBytes::Wifi(0, generation, Some(masked.as_bytes())));
                self.wifi = None;
                changed = true;
            }
        } else if self.wifi != Some(generation) {
            let count = aluminos_shell_wifi_count_v1().clamp(0, 256) as u32;
            let complete = if count == 0 { eco::supply(ShellBytes::Wifi(0, generation, None)) }
            else { (0..count).all(|i| wifi_entry(generation, i).is_some_and(|net|
                eco::supply(ShellBytes::Wifi(i, generation, Some(&net.ssid[..usize::from(net.length)]))))) };
            if complete { self.wifi = Some(generation); }
            changed = self.popup.kind == NETWORK;
        }
        if self.clipboard != Some(clipboard) {
            for index in 0..=256 {
                let entry = aluminos_shell_clipboard_preview_v1(index);
                if entry.id == 0 {
                    if index != 0 || eco::supply(ShellBytes::Clipboard(0, 0, None)) { self.clipboard = Some(clipboard); }
                    break;
                }
                if !eco::supply(ShellBytes::Clipboard(index, entry.id, Some(&entry.text[..entry.length as usize]))) { break; }
            }
            changed |= self.popup.kind == CLIPBOARD;
        }
        changed
    }

    fn refresh(&mut self, input: u64) -> bool {
        let owner = shell_owner();
        let now = owner.application_time();
        let mixer = aluminos_shell_mixer_v1();
        let online = aluminos_shell_network_lease_v1() != 0;
        let notice = aluminos_shell_notice_state_v1(online);
        self.sync_menu(now, &mixer, notice.toast);
        let snap = aluminos_shell_snapshot_v1();
        let viewport_changed = self.snapshot.is_none_or(|old| old.viewport_revision != snap.viewport_revision
            || old.output_width != snap.output_width || old.output_height != snap.output_height);
        let mut panel_dirty = input == 2 || self.menu_changed || self.snapshot != Some(snap);
        let mut outputs_changed = viewport_changed || self.outputs.len() != snap.output_count as usize;
        self.outputs.truncate(snap.output_count as usize);
        for output in 0..snap.output_count {
            let o = aluminos_shell_output_v1(output);
            publish_output(output,&o);
            let info = EcoOutputInfo { x: o.x, y: o.y, width: o.width, height: o.height,
                output, workspace_slot: o.workspace, workspace_count: o.workspace_count };
            if let Some(old) = self.outputs.get_mut(output as usize) {
                outputs_changed |= *old != info;
                *old = info;
            } else { self.outputs.push(info); }
        }
        if outputs_changed {
            eco::set_viewport(snap.output_width, snap.output_height);
            if !self.outputs.iter().copied().all(|o| eco::push_output(o)) {
                self.snapshot = None;
                return false;
            }
            panel_dirty = true;
        }
        let output = if self.popup.view != 0 { self.popup.output } else { aluminos_shell_pointer_output_v1() };
        let out = aluminos_shell_output_v1(output);
        let state=nsa_shell();
        if nsa_refresh_due(output as usize,state.revision,now) {
            let rate=nsa_output(output as usize).refresh;
            debug_assert_eq!(nsa_shell().next_poll,
                now.saturating_add(eco::period_ns(if rate==0 {60_000} else {rate})));
        }
        let (clipboard, unread_notices) = {
            let _mask = owner.enter_native();
            owner.with_interaction(|i| (i.clipboard().generation(), i.notifications().entries().count() as u32))
        };
        let lists_changed = self.sync_lists(clipboard);
        let sampled = self.sample_resources(now);
        let seconds = crate::application_runtime::services().and_then(|s| s.clock.read(now))
            .map_or(-1, |(seconds, _)| seconds as i64);
        let date = seconds.div_euclid(86400);
        let minutes = (seconds.max(0) % 86400) as u32 / 60;
        let power = aluminos_shell_power_v1();
        let (scale, show_desktop) = owner.state(|s| {
            let mut groups = s.window_registry.live().filter_map(|(_, _, w, _, closing)| {
                let g = s.desktop.window_group(w)?;
                (!closing && g.active() == w && s.desktop.window_workspace(w)? == out.workspace as u8
                    && s.desktop.output_layout().for_rect(s.desktop.bounds(w)?) == output as usize).then_some(g.hidden)
            }).peekable();
            (s.desktop.ui_scale_percent(), groups.peek().is_some() && groups.all(|hidden| hidden))
        });
        let status = EcoStatus {
            hour: minutes / 60 % 24, minute: minutes % 60, network_online: u32::from(online),
            wifi_connected: u32::from(aluminos_shell_wifi_link_v1() != 0), wifi_signal: 101,
            volume: mixer.level.into(), muted: mixer.muted.into(), audio_avail: mixer.available.into(),
            battery_pct: u32::try_from(power.percent).unwrap_or(101), charging: u32::from(power.flags >= 0 && power.flags & 2 != 0),
            power_profile: power.profile.into(), unread_notices, input_method: aluminos_shell_input_method_v1().into(),
            ui_scale_pct: scale, show_desktop: u32::from(show_desktop), workspace_slot: out.workspace,
            workspace_count: out.workspace_count, opening_mode: aluminos_shell_opening_v1(output, out.workspace as u8).into(),
        };
        let status_changed = status != self.status;
        let scale_changed = status.ui_scale_pct != self.status.ui_scale_pct;
        if status_changed { eco::set_status(status); }
        let sample=nsa_shell();
        eco::set_details(seconds,sample.cpu,sample.memory);
        let popup_dirty = self.menu_changed || input == self.popup.view && input != 0 || lists_changed
            || status_changed || sampled && self.popup.kind == SYSTEM || self.date != date || viewport_changed;
        self.date = date;
        self.status = status;
        self.next_windows.clear();
        self.next_windows.extend((0..snap.count).filter_map(|i| Decoration::read(i, snap.focused)));
        // The compositor can retire or regroup windows between owner borrows.
        // Keep the last complete hit map until we can submit a coherent list.
        if self.next_windows.len() != snap.count as usize || owner.state(|s| s.shell_revision != snap.revision) {
            self.snapshot = None;
            return false;
        }
        let windows_changed = self.next_windows != self.windows;
        if windows_changed {
            eco::begin_windows();
            if !self.next_windows.iter().all(|w| eco::push_window(w.info)) || !eco::end_windows() { return false; }
            owner.state(|s| {
                s.decoration_views.retain(|view, _| self.next_windows.iter().any(|w| w.view == *view));
                s.retire_configures();
            });
        }
        let mut ok = true;
        for w in self.next_windows.iter().filter(|w| w.view != 0) {
            let reconfigure = windows_changed || scale_changed || viewport_changed;
            if !reconfigure && input != w.view { continue; }
            let info = w.info;
            if reconfigure {
                aluminos_shell_decoration_configured_v1(w.view, info.header_w, info.header_h, w.request);
            }
            let configure = aluminos_shell_decoration_revision_v1(w.view);
            ok &= eco::publish(Surface::Decoration { view: w.view, id: info.id, configure });
        }
        core::mem::swap(&mut self.windows, &mut self.next_windows);
        if panel_dirty || status_changed || windows_changed {
            ok &= eco::publish(Surface::Panel { viewport_revision: snap.viewport_revision });
        }
        if self.popup.view != 0 && popup_dirty {
            let view = self.popup.view;
            let extent = aluminos_shell_popup_extent_v1(view);
            if extent != 0 {
                ok &= eco::publish(Surface::Popup { view, width: (extent >> 32) as u32, height: extent as u32 });
            }
        }
        self.snapshot = ok.then_some(snap);
        self.menu_changed = false;
        ok
    }

    fn input(&mut self, view: u64, command: ShellCommand) {
        use aluminos_input::{Key, KeyState};
        let action = match command {
            ShellCommand::ViewPointer { kind, x, y, button, .. } => {
                let action = eco::pointer(view, kind, x, y, button);
                if view == 2 {
                    let inside = kind != 3 && nsa_hit(view,x,y).kind!=0;
                    let was_inside = core::mem::replace(&mut self.hovering_panel, inside);
                    if !inside && !was_inside && action.kind == 0 { return; }
                }
                action
            }
            ShellCommand::ViewKey { key, state, modifiers, .. } => {
                let pressed = state != KeyState::Released;
                let (_, _, _, scalar, _) = crate::browser_input::view_key_event(key, state, modifiers);
                if let Some(p) = &mut self.popup.password && pressed && key != Key::Escape {
                    self.menu_changed = true;
                    match key {
                        Key::Enter => {
                            if connect_wifi(p.generation, p.index, &p.bytes[..p.len]) != 0 { self.close_menu(); }
                        }
                        Key::Backspace => { p.len = p.len.saturating_sub(1); p.bytes[p.len] = 0; }
                        _ if (32..=126).contains(&scalar) && p.len < p.bytes.len() => {
                            p.bytes[p.len] = scalar as u8;
                            p.len += 1;
                        }
                        _ => {}
                    }
                    EcoAction::default()
                } else {
                    // SAFETY: the owner holds the shell lock and passes only seat values.
                    unsafe { eco::key(view, crate::browser_input::browser_key(key), pressed, modifiers, scalar) }
                }
            }
            ShellCommand::ViewFocus { active, .. } => eco::focus(view, active),
            ShellCommand::ViewResize { .. } => {
                // Viewport and header requests are authoritative in the owner snapshot.
                self.snapshot = None;
                EcoAction::default()
            }
            _ => unreachable!(),
        };
        if action.kind!=0 {
            if crate::browser_diagnostics::verbose_diagnostics() {
                crate::application_runtime::log_line(format_args!("AluminOS: shell-action view={view} kind={} id={}",action.kind,action.arg0));
            }
            let channel=if view==self.popup.view || view==2 {view} else {
                native_decoration(view).map_or(2,|w|w.surface)
            };
            let cmd=NsaCommand{kind:action.kind,view:channel,revision:nsa_shell().revision,
                a:action.arg0,b:action.arg1,c:action.arg2.into(),d:action.arg3.into()};
            if nsa_command(cmd) {self.execute(nsa_next_command());}
        }
        self.refresh(view);
    }

    fn execute(&mut self, a: NsaCommand) {
        let view=a.view;
        // Action numbers and argument order follow derp_ecosystem/model.derp.
        let id = a.a;
        match a.kind {
            0 => return,
            1 => {
                let (x, y) = if view == self.popup.view {
                    shell_owner().state(|s| s.desktop.popup_bounds(view).map(|r| (r.x, r.y))).unwrap_or_default()
                } else { (a.c as i32, a.d as i32) };
                self.open_menu(id as u32, a.b, x, y);
                return;
            }
            2 => { self.close_menu(); return; }
            11 => {
                let mixer = aluminos_shell_mixer_v1();
                let muted = id != 0;
                if muted != (mixer.muted != 0) { aluminos_shell_mixer_set_v1(true, u8::from(muted)); }
                if !muted && a.b != u64::from(mixer.level) { aluminos_shell_mixer_set_v1(false, a.b as u8); }
                return;
            }
            12 => { aluminos_shell_set_power_profile_v1(id as u8); return; }
            13 => { self.popup.password = None; aluminos_shell_wifi_scan_v1(); return; }
            14 => {
                let index = a.b as u32;
                if self.popup.password.is_none() && wifi_entry(id, index).is_some_and(|net| net.personal != 0) {
                    self.popup.password = Some(WifiPassword { generation: id, index, bytes: [0; 64], len: 0 });
                    self.menu_changed = true;
                }
                return;
            }
            19 => {
                aluminos_shell_set_opening_v1(aluminos_shell_snapshot_v1().revision, self.popup.output, 0, id as u8);
                return;
            }
            _ => {}
        }
        self.close_menu();
        let snap = aluminos_shell_snapshot_v1();
        let revision = snap.revision;
        match a.kind {
            3 => { aluminos_shell_open_application_v1(id as u32); }
            4 => { aluminos_shell_task_action_v1(revision, id, false); }
            5..=7 => {
                let Some(w) = (0..snap.count).map(|i| aluminos_shell_window_v1(i))
                    .find(|w| w.id == id && w.closing == 0) else { return; };
                match a.kind {
                    5 => { aluminos_shell_task_action_v1(revision, w.group, true); }
                    6 => { aluminos_shell_maximize_v1(revision, id, w.maximized == 0); }
                    _ if w.application != 0 => { aluminos_shell_request_sdl_close_v1(id); }
                    _ => {}
                }
            }
            8 => { aluminos_shell_switch_workspace_v1(revision, id as u32, a.b as u8); }
            9 => { aluminos_shell_show_desktop_v1(revision, id as u32); }
            10 => { aluminos_shell_group_tab_v1(id, a.b, a.c != 0); }
            15 => { aluminos_shell_clipboard_restore_v1(id); }
            16 => { aluminos_shell_select_input_method_v1(id as u8); }
            17 => { aluminos_shell_request_reboot_v1(); }
            18 => aluminos_shell_request_shutdown_v1(),
            _ => {}
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_bounds_v1(id:u64,x:i32,y:i32,width:u32,height:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let title_height = owner.state(|s| s.desktop.title_height());
 let Some((_,body_height))=crate::browser_input::view_content_size_with_title(width,height,title_height) else{return 0;};
 let resize=owner.state(|s|{
  let requested=aluminos_scene::Rect{x,y,width,height};
  s.request_shell_bounds(id,requested,|bytes|owner.ensure_heap(bytes))
 });
 let Some((window,generation))=resize else{return 0;};
 crate::browser_guest::native_failure(format_args!("shell-bounds id={id} x={x} y={y} width={width} height={height}"));
 if generation!=0 {owner.shell_resize_view(window,generation,width,body_height);}1
}
/// Frontend requests are marshalled to the existing browser owner. A resize
/// changes visible window geometry only when its matching frame is adopted.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_fullscreen_v1(view:u64,enabled:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();
 if enabled>1 {return 0;}
 let resize=owner.state(|s|s.request_fullscreen(view,enabled!=0,|bytes|owner.ensure_heap(bytes)));
 let Some((window,generation,width,height))=resize else{return 0;};
 if generation!=0 {owner.shell_resize_view(window,generation,width,height);}1
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_fullscreen_state_v1(view:u64)->u32 {
 let owner=shell_owner();owner.assert_owner();owner.state(|s|u32::from(s.configured_fullscreen(view)))
}
use crate::derpl_bridge::eco::EcoRegion as Region;
fn native_decoration(view:u64)->Option<NsaWindow> {
    let id=shell_owner().state(|s|s.sdl_windows.native_id(*s.decoration_views.get(&view)?))?;
    Some(nsa_window(nsa_runtime().provider,id))
}
fn submit_regions(view:u64,input:&[Region])->bool {
    let (layer,layout,epoch)=if view==2 {
        let s=nsa_shell();
        (view,s.layout,s.panel_epoch)
    } else {
        // A hide/show or client-decoration change can allocate another
        // compositor view for the same live surface. The surface owns the
        // layer and the new view supersedes the earlier view's hit map.
        let Some(w)=native_decoration(view) else {return true;};
        let key=nsa_runtime().provider;
        if !nsa_decoration(key,w.id,w.surface,view) {return false;}
        (w.surface,view,w.overlay_epoch)
    };
    let Some(epoch)=epoch.checked_add(1) else {return false;};
    let mut words=Vec::new();
    if words.try_reserve_exact(input.len().saturating_mul(6)).is_err() {return false;}
    for r in input {
        let (kind,target)=match (view,r.target) {
            (2,0)=>(1,0),
            (2,1..=3)=>(4,nsa_applet(view,r.target as u32)),
            (_,0)=>(2,0),
            _=>(3,r.target),
        };
        words.extend([kind,target,r.x as u64,r.y as u64,r.width.into(),r.height.into()]);
    }
    nsa_regions(layer,layout,epoch,&words)
}
/// # Safety
/// Owner-only C++ binder passes count initialized Region values borrowed for call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_regions_v1(view:u64,revision:u64,regions:*const Region,count:usize)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let Some(bytes)=count.checked_mul(core::mem::size_of::<Region>()).filter(|n|*n<=isize::MAX as usize) else{return 0;};
 if count!=0 && (regions.is_null() || (regions as usize)%core::mem::align_of::<Region>()!=0
  || (regions as usize).checked_add(bytes).is_none()) {return 0;}
 // SAFETY: live aligned descriptor array supplied by the same native binder;
 // checked span arithmetic prevents invalid slice sizes or wrapping addresses.
 let input=if count==0 {&[]}else{unsafe {core::slice::from_raw_parts(regions,count)}};
 if crate::browser_diagnostics::verbose_diagnostics() {
  crate::browser_guest::native_failure(format_args!("shell-regions count={count}"));
  for r in input {crate::browser_guest::native_failure(format_args!("shell-region x={} y={} width={} height={} target={}",r.x,r.y,r.width,r.height,r.target));}
 }
 let mut owned=alloc::vec::Vec::new();if owned.try_reserve_exact(count).is_err(){return 0;}
  let mut controls=alloc::vec::Vec::new();if controls.try_reserve_exact(count).is_err(){return 0;}
  for r in input {
   let rect=aluminos_scene::Rect{x:r.x,y:r.y,width:r.width,height:r.height};
   if r.target==0 {owned.push(rect);}else{controls.push((r.target,rect));}
  }
  let valid=owner.state(|s|if view==2 {revision==s.shell_viewport_revision}
      else {s.decoration_views.contains_key(&view) && s.applied_configure(view)==revision});
  let accepted = valid && submit_regions(view,input) && owner.submit_shell_frame(view,revision,owned,controls);
  u32::from(accepted)
}

pub fn dispatch(owner:&crate::browser_owner::BrowserOwner,command:crate::browser_input::Command)->Option<Result<crate::browser_input::Dispatch,u32>> {
 use crate::browser_input::{Command,Dispatch};
 let (surface,command)=match command {
  Command::SurfacePointer{view,configure,kind,x,y,button,buttons,modifiers,dx,dy}=>(Some(view),Command::ViewPointer{window:None,configure,kind,x,y,button,buttons,modifiers,dx,dy}),
  Command::SurfaceFocus{view,active}=>(Some(view),Command::ViewFocus{window:None,active}),
  Command::SurfaceKey{view,key,state,modifiers}=>(Some(view),Command::ViewKey{window:None,key,state,modifiers}),
  command=>(None,command),
 };
 let window=match command {Command::ViewPointer{window,..}|Command::ViewKey{window,..}|Command::ViewFocus{window,..}=>window,Command::ViewResize{window,..}=>Some(window),_=>return None};
 if let Some(window)=window && let Some(id)=owner.state(|s|s.sdl_windows.native_id(window)) {
  return Some(Ok(crate::desktop_window::route_window_command(id,command)));
 }
 let view=owner.state(|s| if let Some(view)=surface {s.accepts_view(view).then_some(view)}else{match window {Some(window)=>s.window_registry.live().find(|(_,_,w,_,closing)|*w==window && !closing).map(|(_,v,_,_,_)|v.0),None=>s.shell_view}});
 let Some(view)=view else{return Some(Ok(Dispatch::Rejected(2)));};
 // A down/move/wheel measured against a retained pre-resize frame cannot
 // target the newly configured document. Releases/leave still drain held input.
 if !crate::browser_input::pointer_matches_configure(command,owner.state(|s|s.applied_configure(view))) {
  return Some(Ok(Dispatch::Rejected(2)));
 }
 if owns_view(view) && let Some(shell) = SHELL.get() {
     shell.lock().input(view, command);
     return Some(Ok(Dispatch::Completed));
 }
 Some(Ok(Dispatch::Rejected(2)))
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LaunchText { bytes: *const u8, len: usize }

impl LaunchText {
    /// Caller provides readable UTF-8 bytes for the duration of this call.
    unsafe fn copy(self) -> Result<Option<alloc::string::String>, ()> {
        if self.bytes.is_null() { return if self.len == 0 { Ok(None) } else { Err(()) }; }
        if self.len > 4096 { return Err(()); }
        // SAFETY: the owner lends this span until the synchronous native call returns.
        let bytes = unsafe { core::slice::from_raw_parts(self.bytes, self.len) };
        Ok(Some(core::str::from_utf8(bytes).map_err(|_| ())?.into()))
    }
}

pub(crate) fn launch_workspace(key: u64) -> aluminos_desktop::launch_rules::Workspace {
    aluminos_desktop::launch_rules::Workspace { output: (key >> 8) as usize, slot: key as u8 }
}

/// # Safety
/// All non-null text spans must be readable for their specified lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_launch_rule_v1(from: u64, to: u64, app: LaunchText,
    directory: LaunchText, media: LaunchText, zone: u8) -> bool {
    use aluminos_desktop::{launch_rules::Rule, tiling::Zone};
    // SAFETY: the calling shell holds every configuration string through this call.
    let (Ok(Some(app)), Ok(directory), Ok(media_type)) = (unsafe { (app.copy(), directory.copy(), media.copy()) }) else { return false };
    let zone = match zone {
        0 => None, 1 => Some(Zone::Max), 2 => Some(Zone::Left), 3 => Some(Zone::Right),
        4 => Some(Zone::TopLeft), 5 => Some(Zone::TopRight), 6 => Some(Zone::BottomLeft),
        7 => Some(Zone::BottomRight), _ => return false,
    };
    let rule = Rule { from: launch_workspace(from), to: launch_workspace(to), group: None, app, directory, media_type, zone };
    shell_owner().state(|s| s.desktop.set_launch_rule(rule).is_ok())
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_launch_source_v1() -> u64 {
    shell_owner().state(|s| {
        let output = s.desktop.output_layout().for_rect(aluminos_desktop::shell::active_output(&s.desktop));
        let slot=s.desktop.active_workspace(output);
        let source=nsa_launch_source(output);
        if source as u8==slot {source} else {((output as u64)<<8)|u64::from(slot)}
    })
}

pub(crate) fn launch_derpbird(url:&[u8])->bool {
    use aluminos_native_services::NativeServices as _;
    const EXE:&str="/usr/lib/derpbird/bin/ladybird";
    let fs=shell_owner().filesystem();
    if fs.path_metadata(EXE.as_bytes(),true).is_err() &&
        !aluminos_linux::path::overlay_fallback(EXE).is_some_and(|p|fs.path_metadata(p.as_bytes(),true).is_ok()) {
        crate::application_runtime::log_line(format_args!("AluminOS: DerpBird missing path={EXE}"));
        return false;
    }
    let mut args=b"--env\0WAYLAND_DISPLAY=wayland-0\0".to_vec();
    args.extend_from_slice(EXE.as_bytes());
    args.push(0);
    if !url.is_empty() {
        args.extend_from_slice(url.strip_suffix(&[0]).unwrap_or(url));
        args.push(0);
    }
    crate::linux_runtime::launch(&args)
}

/// UI names the application role; native policy owns its root target and view.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_open_application_v1(application:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let accepted=match application {
     1=>launch_derpbird(&[]),
     4=>crate::desktop_window::launch_camera(),
     _=>false,
 };
 crate::browser_guest::native_failure(format_args!("shell-application kind={application} accepted={accepted}"));
 u32::from(accepted)
}

/// Allocate one local-coordinate decoration producer for a registered window.
/// DerpL uses the view to retain per-window input geometry.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_decoration_v1(id:u64)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s| {
        let Some(window)=s.window_registry.window(aluminos_desktop::shell::AppWindowId(id)) else{return 0;};
        if s.desktop.is_client_decorated(window) {return 0;}
        if let Some((&view,_))=s.decoration_views.iter().find(|(_,w)|**w==window) {return view;}
        if s.desktop.set_resizable(window,true).is_err() {return 0;}
        let Ok(view)=s.window_registry.allocate_surface_view() else{return 0;};
        s.decoration_views.insert(view.0,window);
        view.0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_decoration_configured_v1(view:u64,width:u32,height:u32,request:u64) {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s| s.decoration_configured(view, width, height, request).expect("live decoration configure"));
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_decoration_revision_v1(view:u64)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s|s.applied_configure(view))
}

/// Allocate a transient with coordinates local to its owning producer. The
/// compositor alone applies the window origin and constrains it to the output.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_v1(parent:u64,x:i32,y:i32,width:u32,height:u32)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s| {
        use aluminos_desktop::PopupParent;
        let (parent,y)=if s.shell_view==Some(parent) {(PopupParent::Desktop,y)}
        else if s.desktop.popup_bounds(parent).is_some() {(PopupParent::Surface(parent),y)}
        else if let Some(w)=s.decoration_views.get(&parent) {(PopupParent::Window(*w),y)}
        else if let Some((_,_,w,_,_))=s.window_registry.live().find(|(_,v,_,_,closing)|v.0==parent && !closing) {
            let Some(y)=y.checked_add(s.desktop.title_height() as i32) else{return 0;};(PopupParent::Window(w),y)
        } else {return 0;};
        if let PopupParent::Window(w)=parent {if s.desktop.focused()!=Some(w) && s.desktop.focus_window(w).is_err() {return 0;}}
        let Ok(view)=s.window_registry.allocate_surface_view() else{return 0;};
        let anchor=aluminos_scene::Rect{x,y,width:0,height:0};
        if s.desktop.open_popup(view.0,parent,anchor,width,height,1).is_err() {return 0;}
        view.0
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_pointer_output_v1()->u32 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s|s.desktop.pointer().map_or(0,|p|s.desktop.output_layout().nearest(p).0 as u32))
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_blackout_v1(output:u32)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s|{
        let Ok(view)=s.window_registry.allocate_surface_view() else{return 0;};
        if s.desktop.open_blackout(view.0,output as usize).is_err(){return 0;}
        view.0
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_overlay_v1(x:i32,y:i32,width:u32,height:u32,pointer_input:bool)->u64 {
    let owner=shell_owner();owner.assert_owner();
    owner.state(|s| {
        let Ok(view)=s.window_registry.allocate_surface_view() else{return 0;};
        let anchor=aluminos_scene::Rect{x,y,width:0,height:0};
        if s.desktop.open_overlay(view.0,anchor,width,height,1,pointer_input).is_err(){return 0;}
        view.0
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_extent_v1(view: u64) -> u64 {
    let owner = shell_owner();
    owner.assert_owner();
    owner.state(|s| s.desktop.popup_bounds(view).map_or(0, |r| (u64::from(r.width) << 32) | u64::from(r.height)))
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_height_v1(view: u64, height: u32) -> bool {
    let owner = shell_owner();
    owner.assert_owner();
    owner.state(|s| s.desktop.request_popup_height(view, height).is_ok())
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_alive_v1(view:u64)->u32 {
    let owner=shell_owner();owner.assert_owner();u32::from(owner.state(|s|s.desktop.popup_bounds(view).is_some()))
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_close_v1(view:u64)->u32 {
    let owner=shell_owner();owner.assert_owner();
    let closed=owner.state(|s|s.desktop.dismiss_popup(view).expect("owned popup"));
    if closed {owner.composition_changed();}u32::from(closed)
}

/// Only captures taken after the popup has been configured may publish it.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_ready_v1(view:u64)->u32 {
    let owner=shell_owner();owner.assert_owner();u32::from(owner.state(|s|s.desktop.ready_popup(view)))
}
