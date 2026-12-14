//! Owner-only shell bridge. Scalars cross ordinary native calls, never a protocol.
use crate::browser_owner::shell_owner;
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_input_method_v1() -> u8 {
    use aluminos_browser_interaction::NativeServices;
    let owner = shell_owner();
    let _mask = owner.enter_native();
    owner.with_interaction(|i| match i.input_method() {
        aluminos_interaction::InputMethod::Latin => 0,
        aluminos_interaction::InputMethod::PinyinTest => 1,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_select_input_method_v1(method: u8) -> bool {
    use aluminos_browser_interaction::NativeServices;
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
    use aluminos_browser_interaction::NativeServices;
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
    use aluminos_browser_interaction::NativeServices;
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
    use aluminos_browser_interaction::NativeServices;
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

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_take_launcher_anchor_v1() -> ClipboardAnchor {
    shell_owner().state(|s| s.desktop.take_launcher_anchor().map_or(
        ClipboardAnchor { x: 0, y: 0, pending: 0 },
        |point| ClipboardAnchor { x: point.x, y: point.y, pending: 1 }))
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_take_clipboard_anchor_v1() -> ClipboardAnchor {
    shell_owner().state(|s| s.desktop.take_clipboard_anchor().map_or(
        ClipboardAnchor { x: 0, y: 0, pending: 0 },
        |point| ClipboardAnchor { x: point.x, y: point.y, pending: 1 }))
}

#[repr(C)]
pub struct ClipboardPreview {
    id: u64,
    length: u32,
    text: [u8; 400],
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_clipboard_preview_v1(index: u32) -> ClipboardPreview {
    use aluminos_browser_interaction::NativeServices;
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
    use aluminos_browser_interaction::NativeServices;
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
pub(crate) fn take_wifi_request() -> Option<WifiRequest> { WIFI_REQUEST.with(Option::take) }

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_wifi_connect_v1(generation: u64, index: u32, password: *const u8, length: usize) -> u32 {
    shell_owner().assert_owner();
    if password.is_null() || !(8..=64).contains(&length) { return 0; }
    let Some(net) = wifi_entry(generation, index) else { return 0 };
    if net.personal == 0 { return 0; }
    // The shell binding lends a live immutable UTF-8 string for this call.
    let password = unsafe { core::slice::from_raw_parts(password, length) };
    let Ok(profile) = aluminos_network::wifi::PersonalProfile::new(&net.ssid[..usize::from(net.length)], password) else { return 0 };
    let queued = WIFI_REQUEST.with(|request| {
        if request.is_some() { return 0; }
        *request = Some(WifiRequest { bssid: net.bssid, profile });
        1
    });
    if queued != 0 {
        drop(AUTOCONNECT_PROFILE.with(Option::take));
    }
    queued
}

static AUTOCONNECT_PROFILE: crate::local_lock::LocalLock<Option<(aluminos_network::wifi::PersonalProfile, u8)>> =
    crate::local_lock::LocalLock::new(None);

fn try_dispatch_autoconnect() {
    if WIFI_LINK.load(core::sync::atomic::Ordering::Acquire) != 0 {
        drop(AUTOCONNECT_PROFILE.with(Option::take));
        return;
    }
    if WIFI_REQUEST.with(|slot| slot.is_some()) {
        return;
    }
    let Some((profile, retries_left)) = AUTOCONNECT_PROFILE.with(Option::take) else {
        return;
    };
    if let Some(network) = WIFI_NETWORKS.with(|scan| scan.networks.iter().find(|net|
        net.personal != 0 && &net.ssid[..usize::from(net.length)] == profile.ssid()).copied()) {
        drop(WIFI_REQUEST.with(|slot| slot.replace(WifiRequest { bssid: network.bssid, profile })));
    } else if retries_left > 0 {
        drop(AUTOCONNECT_PROFILE.with(|slot| slot.replace((profile, retries_left - 1))));
        SCAN_REQUESTED.store(true, core::sync::atomic::Ordering::Release);
    }
}

pub(crate) fn autoconnect(profile: aluminos_network::wifi::PersonalProfile) {
    drop(AUTOCONNECT_PROFILE.with(|slot| slot.replace((profile, 6))));
    try_dispatch_autoconnect();
}

static NETWORK_LEASE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub(crate) fn publish_network_lease(address: Option<[u8; 4]>, wifi: bool) {
    let lease = address.map_or(0, |address| (if wifi { 2u64 } else { 1u64 }) << 32 | u64::from(u32::from_be_bytes(address)));
    NETWORK_LEASE.store(lease, core::sync::atomic::Ordering::Release);
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_network_lease_v1() -> u64 {
    NETWORK_LEASE.load(core::sync::atomic::Ordering::Acquire)
}

static WIFI_LINK: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_link_v1() -> u64 {
    WIFI_LINK.load(core::sync::atomic::Ordering::Acquire)
}

fn link_id(bssid: [u8; 6]) -> u64 {
    bssid.into_iter().fold(1, |id, byte| (id << 8) | u64::from(byte))
}

pub(crate) fn publish_wifi_link(bssid: Option<[u8; 6]>) {
    WIFI_LINK.store(bssid.map_or(0, link_id), core::sync::atomic::Ordering::Release);
    if bssid.is_some() {
        drop(AUTOCONNECT_PROFILE.with(Option::take));
    }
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
        scan.generation = scan.generation.checked_add(1).expect("Wi-Fi scan generation");
        core::mem::replace(&mut scan.networks, entries)
    }));
    try_dispatch_autoconnect();
}

static SCAN_REQUESTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
pub(crate) fn take_wifi_scan() -> bool { SCAN_REQUESTED.swap(false, core::sync::atomic::Ordering::AcqRel) }

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_wifi_scan_v1() -> bool {
    if aluminos_shell_wifi_generation_v1() == 0 || aluminos_shell_wifi_link_v1() != 0 { return false; }
    !SCAN_REQUESTED.swap(true, core::sync::atomic::Ordering::AcqRel)
}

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
    net.connected = u8::from(WIFI_LINK.load(core::sync::atomic::Ordering::Acquire) == link_id(net.bssid));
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
    let Some(flags) = power.battery_flags else { return 0; };
    let Some(rate) = power.battery_rate_mw.filter(|&r| r > 0) else { return 0; };
    let Some(rem) = power.battery_remaining_mwh else { return 0; };
    let mwh = if flags & 1 != 0 {
        rem
    } else if flags & 2 != 0 {
        power.battery_full_mwh.unwrap_or(0).saturating_sub(rem)
    } else {
        return 0;
    };
    let mins = (u64::from(mwh) * 60 + u64::from(rate) / 2) / u64::from(rate);
    i32::try_from(mins).unwrap_or(i32::MAX)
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
    shell_owner().refresh_choices(output as usize).get(option as usize).copied().unwrap_or(0)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_refresh_select_v1(output:u32,rate:u32)->u32 {
    u32::from(shell_owner().request_refresh(output as usize,rate))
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
unsafe extern "C" {
 fn aluminos_shell_v1_start_desktop(view:u64)->u32;
 fn aluminos_shell_v1_tick(view:u64);
 fn aluminos_shell_v1_configure_ready(view:u64);
}
pub fn start() {
 let owner=shell_owner();owner.assert_owner();
 owner.attach_shell(2);
 // SAFETY: authenticated engine owner after ordinary startup, no native borrow;
 // the fresh view loads its document from the packaged Ladybird resources.
 let status=unsafe {aluminos_shell_v1_start_desktop(2)};
 crate::browser_guest::native_failure(format_args!("shell-start status={status}"));
 assert_eq!(status,0,"shell view startup");

}
fn configure_applied(view:u64,generation:u64) {
 shell_owner().state(|s|s.configure_applied(view,generation));
 // SAFETY: completed resize on the fixed owner, live scalar identity, and the
 // state borrow has ended before requesting native display-list recording.
 unsafe {aluminos_shell_v1_configure_ready(view);}
}
static DESKTOP_READY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
pub fn desktop_ready() -> bool { DESKTOP_READY.load(core::sync::atomic::Ordering::Acquire) }
pub fn tick() {
 crate::derpbird_controller::poll();
 // SAFETY: outer owner pump returned; no callback, mask or native borrow spans it.
 unsafe {aluminos_shell_v1_tick(2)}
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
#[derive(Clone,Copy)]
#[repr(C)]
pub struct Region {pub x:i32,pub y:i32,pub width:u32,pub height:u32,pub target:u64}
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
  let accepted = owner.submit_shell_frame(view,revision,owned,controls);
  if accepted && view == 2 { DESKTOP_READY.store(true,core::sync::atomic::Ordering::Release); }
  u32::from(accepted)
}

/// # Safety
/// Always consumes one valid static owner-task capture from the C++ embedding.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_schedule_retirement_v1(task:aluminos_browser_runtime::BrowserTask)->u32 {
 let owner=shell_owner();owner.assert_owner();
 // SAFETY: capture ownership/lifetime forwarded from the trusted UI embedding.
 match unsafe {owner.try_enqueue(task)} {
  Ok(())=>1,
  Err(task)=>{
   let _mask=owner.irq_mask();
   // SAFETY: rejected task stayed caller-owned; destroy exactly once on owner,
   // outside any State/Desktop borrow, under the ordinary native allocator mask.
   unsafe {task.destroy.expect("retirement destructor")(task.capture)};0
  }
 }
}

unsafe extern "C" {
 fn aluminos_derpbird_close_inspector(view:u64)->u32;
 fn aluminos_derpbird_focus_address(view:u64)->u32;
 fn aluminos_shell_v1_pointer(view:u64,kind:u32,x:i32,y:i32,button:u32,buttons:u32,modifiers:u32,dx:i32,dy:i32)->u32;
 fn aluminos_shell_v1_interaction_focus(view:u64,active:u32)->u32;
 fn aluminos_shell_v1_dispatch_key(view:u64,key:u32,modifiers:u32,scalar:u32,repeat:u32,event:aluminos_browser_interaction::KeyEvent)->u32;
 fn aluminos_shell_v1_resize(view:u64,width:u32,height:u32)->u32;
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
 let parent=view;
 let original=command;
 let Some((view,command,is_browser))=owner.state(|s| match s.browser_frames.get_mut(&parent) {
     Some(frames) => frames.input(parent,command).map(|(view,command)|(view,command,true)),
     None => Some((parent,command,false)),
 }) else { return Some(Ok(Dispatch::Rejected(2))); };
 if view==1 && !is_browser {
  let legacy=match command {
   Command::ViewPointer{kind:kind @ (4|6),x,y,buttons,modifiers,dx,dy,..}=>Command::Wheel{precise:kind==6,x,y,buttons,modifiers,dx,dy},
   Command::ViewPointer{kind,x,y,button,buttons,modifiers,..}=>Command::Pointer{kind,x,y,button,buttons,modifiers},
   Command::ViewKey{key,state,modifiers,..}=>Command::Key{key,state,modifiers},
   Command::ViewFocus{active,..}=>Command::Focus(active),
   Command::ViewResize{width,height,..}=>Command::Resize{width,height},_=>unreachable!()};
  let result=crate::browser_input::dispatch(legacy);
  if matches!(result,Ok(Dispatch::Completed)) {
   if let Command::ViewResize{generation,..}=command {configure_applied(view,generation);}
  }
  return Some(result);
 }
 // SAFETY: fixed engine owner, no state/desktop/input borrow or outer mask;
 // numeric native identities are live and all event values are bounded by seat.
 let status=unsafe {
 if is_browser && matches!(command,Command::ViewKey{key:aluminos_input::Key::Us('l'),state:aluminos_input::KeyState::Pressed,modifiers,..} if modifiers&(4|8|16)==4) {
     let status=aluminos_derpbird_focus_address(parent);
     if status==0 {owner.state(|s|s.browser_frames.get_mut(&parent).unwrap().focus_chrome());}
     return Some(crate::browser_input::view_disposition(command,status));
 }
 if is_browser && matches!(command,Command::ViewPointer{kind:0,..}) {
     // SAFETY: the retained hit target is live on the native owner.
     let focus=aluminos_shell_v1_interaction_focus(view,1);
     if focus!=0 {return Some(crate::browser_input::view_disposition(command,focus));}
 }
 match command {
  Command::ViewPointer{kind,x,y,button,buttons,modifiers,dx,dy,..}=>aluminos_shell_v1_pointer(view,kind,x,y,button,buttons,modifiers,dx,dy),
  Command::ViewFocus{active,..}=>aluminos_shell_v1_interaction_focus(view,u32::from(active)),
  Command::ViewKey{key,state,modifiers,..}=>{
   let (kind,label)=crate::browser_input::system_key(key);
   let (_,key,encoded,scalar,repeat)=crate::browser_input::view_key_event(key,state,modifiers);
   aluminos_shell_v1_dispatch_key(view,key,encoded,scalar,repeat,aluminos_browser_interaction::KeyEvent{key:kind,us_label:label,pressed:u32::from(state!=aluminos_input::KeyState::Released),modifiers})
  },
  Command::ViewResize{width,height,..}=>aluminos_shell_v1_resize(view,width,height),_=>unreachable!()}};
 if status==0 {
  if is_browser {owner.state(|s| {if let Some(frames)=s.browser_frames.get_mut(&parent) {frames.accept_input(view,original,command);}});}
  if let Command::ViewResize{generation,..}=command {configure_applied(view,generation);}
 }
 Some(crate::browser_input::view_disposition(command,status))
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
        ((output as u64) << 8) | u64::from(s.desktop.active_workspace(output))
    })
}

/// # Safety
/// Optional media path and type must be readable through this synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_shell_new_browser_v1(source: u64, path: LaunchText, media: LaunchText)->Window {
 // SAFETY: borrowed strings are copied before entering the window owner.
 let (Ok(path), Ok(media)) = (unsafe { (path.copy(), media.copy()) }) else { return Window::default() };
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{
  let o=aluminos_desktop::shell::active_output(&s.desktop);
  let scale = s.desktop.ui_scale_percent();
  let width=o.width.saturating_sub(96).min(800 * scale / 100);
  let height=o.height.saturating_sub(120).min(560 * scale / 100);
  let Ok(bounds)=aluminos_desktop::shell::fit_on_output_for(aluminos_scene::Rect{x:o.x.saturating_add(48),y:o.y.saturating_add(72),width,height},o,s.desktop.panel_height(),s.desktop.title_height()) else{return Window::default();};
  let Ok(id)=s.window_registry.create(&mut s.desktop,aluminos_desktop::shell::WindowRole::Browser,bounds,aluminos_scene::Color::rgba(255,255,255,255)) else{return Window::default();};
  let window=s.window_registry.window(id).expect("new window");s.desktop.set_resizable(window,true).expect("new window resize");
  let app = if path.is_some() { "media" } else { "derpbird.desktop" };
  if let Some(rule) = s.desktop.launch_rule(launch_workspace(source), app, path.as_deref(), media.as_deref()).cloned() {
      if s.desktop.route_launched_window(window, &rule).is_ok() {
          s.window_registry.observe_bounds(&s.desktop, id).expect("registered routed browser");
      }
  }
  let view=s.window_registry.view(id).expect("new view");s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision");
  crate::browser_guest::native_failure(format_args!("shell-created id={} view={}",id.0,view.0));
  let bounds=s.desktop.bounds(window).expect("new window bounds");
  let group=s.desktop.window_group(window).expect("new window group");
  Window{output:s.desktop.output_layout().for_rect(bounds) as u32,header_request:0,header_width:bounds.width,header_height:bounds.height,id:id.0,view:view.0,x:bounds.x,y:bounds.y,width:bounds.width,height:bounds.height,application:0,closing:0,workspace:u32::from(s.desktop.window_workspace(window).unwrap_or(1)),group:group.id.0,active:id.0,tab_index:group.tabs().iter().position(|tab|*tab==window).expect("new tab") as u32,can_maximize:u32::from(s.desktop.can_maximize(window)),maximized:u32::from(s.desktop.is_maximized(window)),hidden:u32::from(group.hidden),third_slot_plus_one:group.third.map_or(0, |slot| u32::from(slot)+1)}
 })
}
/// A detached inspector still belongs to the source browser's tab lifecycle.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_close_inspector_v1(id:u64)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let view=owner.state(|s| {
     let view=s.window_registry.view(aluminos_desktop::shell::AppWindowId(id))?.0;
     s.browser_frames.values().any(|frames|frames.detached.contains_key(&view)).then_some(view)
 });
 let Some(view)=view else{return 0;};
 // SAFETY: this live inspector callback is posted outside the desktop borrow.
 if unsafe {aluminos_derpbird_close_inspector(view)}==0 {1} else {2}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_begin_browser_close_v1(id:u64)->u64 {
 let owner=shell_owner();owner.assert_owner();
 owner.state(|s|{
  let Some((_,view,_,role,closing))=s.window_registry.live().find(|(app,..)|app.0==id) else{return 0;};
  if closing || view.0==1 || role!=aluminos_desktop::shell::WindowRole::Browser {return 0;}
  let Ok(token)=s.window_registry.begin_close(aluminos_desktop::shell::AppWindowId(id)) else{return 0;};
  if let Some(frames)=s.browser_frames.get_mut(&view.0) {frames.closing=true;frames.retire_closed();}
  s.shell_browser_closes.push((view.0,token));s.shell_revision=s.shell_revision.checked_add(1).expect("shell revision");view.0
 })
}
/// Called by the owner embedding only after its stopped FIFO barrier, or a
/// factory rejection which created no producer (argument/immutable-resource error).
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_finish_browser_close_v1(view:u64,proof:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();if !matches!(proof,1|2){return 0;}
 let result = owner.state(|s| {
     let index = s.shell_browser_closes.iter().position(|(v, _)| *v == view)?;
     let (_, token) = s.shell_browser_closes[index];
     if s.browser_frames.get(&view).is_some_and(|frames| !frames.retiring.is_empty()) { return None; }
     let previous_focus = s.desktop.focused();
     if !s.window_registry.finish_close(&mut s.desktop, token, true).ok()? { return None; }
     s.browser_frames.remove(&view);
     s.retire_configures();
     s.shell_browser_closes.remove(index);
     s.shell_revision = s.shell_revision.checked_add(1).expect("shell revision");
     let focus = s.desktop.focused();
     Some((previous_focus != focus).then_some(focus))
 });
 let Some(changed_focus) = result else { return 0; };
 if let Some(focus) = changed_focus { owner.workspace_focus(focus); }
 owner.composition_changed();
 crate::application_runtime::record(format_args!("shell-closed view={view} proof={proof}"));
 1

}

/// UI names the application role; native policy owns its root target and view.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_open_application_v1(application:u32)->u32 {
 let owner=shell_owner();owner.assert_owner();
 let accepted=match application {
     3=>crate::desktop_window::launch_vkquake(&[]),
     4=>crate::desktop_window::launch_camera(),
     _=>false,
 };
 crate::browser_guest::native_failure(format_args!("shell-application kind={application} accepted={accepted}"));
 u32::from(accepted)
}

/// Allocate one local-coordinate decoration producer for a registered window.
/// The engine and executable code remain shared with the desktop shell.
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
    if owner.state(|s|s.decoration_configured(view,width,height,request).expect("live decoration configure")) {
        // SAFETY: owner-thread view is live and has accepted this viewport.
        unsafe {aluminos_shell_v1_configure_ready(view);}
    }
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

/// UI has constructed its menu DOM. Only subsequent display-list captures may
/// publish it; already-recorded blank/about:blank frames keep their old token.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_shell_popup_ready_v1(view:u64)->u32 {
    let owner=shell_owner();owner.assert_owner();u32::from(owner.state(|s|s.desktop.ready_popup(view)))
}
