//! One authenticated diagnostics connection on the runtime network owner.
use alloc::{format, vec, vec::Vec};
use aluminos_network::{Connection, Network, Received, State};
use core::sync::atomic::{AtomicU32, Ordering};
use crate::system_power::{reboot_requested, reset_machine};
use hmac::{Hmac, Mac};
use sha2::Sha256;

static PCI: spin::Once<alloc::string::String> = spin::Once::new();
pub(crate) fn inventory(functions: &[aluminos_pci::Function]) {
    use core::fmt::Write;
    PCI.call_once(|| {
        let mut out = alloc::string::String::new();
        for f in functions {
            let a = f.address;
            if let Some((sv, sd)) = f.subsystem {
                writeln!(out, "pci {:04x}:{:02x}:{:02x}.{} {:04x}:{:04x} subsys={:04x}:{:04x} rev={:02x} class={:02x}{:02x}{:02x}",
                    a.segment, a.bus, a.device(), a.function(), f.vendor_id, f.device_id, sv, sd, f.revision, f.class, f.subclass, f.programming_interface).ok();
            } else {
                writeln!(out, "pci {:04x}:{:02x}:{:02x}.{} {:04x}:{:04x} rev={:02x} class={:02x}{:02x}{:02x}",
                    a.segment, a.bus, a.device(), a.function(), f.vendor_id, f.device_id, f.revision, f.class, f.subclass, f.programming_interface).ok();
            }
        }
        out
    });
}
struct Config {
    port: u16,
    boot_id: [u8; 16],
    key: [u8; 32],
}
static CONFIG: spin::Once<Config> = spin::Once::new();
static LAUNCH: crate::local_lock::LocalLock<Option<(u8,Vec<u8>)>> = crate::local_lock::LocalLock::new(None);

// Only the foreground owner may wake or join application threads. A
// delayed stop must never act on the next launch.
static STOP_PID: AtomicU32 = AtomicU32::new(0);

pub(crate) fn has_pending_launch() -> bool {
    STOP_PID.load(Ordering::Acquire) != 0 || LAUNCH.with(|slot| slot.is_some())
}

pub(crate) fn dispatch_launch() {
    let stop = STOP_PID.swap(0, Ordering::AcqRel);
    if stop != 0 && stop == crate::win64_multiprocess::primary_pid() {
        crate::win64_runtime::request_shutdown();
    }
    let Some((app,arguments)) = LAUNCH.with(Option::take) else {return;};
    let accepted = match app {
        1 => {
            unsafe extern "C" { fn aluminos_desktop_launch_browser(url: *const u8, length: usize) -> bool; }
            let url = arguments.strip_suffix(&[0]).unwrap_or(&arguments);
            unsafe { aluminos_desktop_launch_browser(url.as_ptr(), url.len()) }
        }
        2 => crate::shell_native::aluminos_shell_open_application_v1(1) != 0,
        3 => crate::desktop_window::launch_vkquake(&arguments),
        4 => crate::desktop_window::launch_camera(),
        5 => crate::win64_runtime::launch(&arguments),
        6 => crate::linux_vm::launch(&arguments),
        7 => crate::ext4_stress::launch(&arguments),
        8 => crate::linux_runtime::launch(&arguments),
        _ => return,
    };
    crate::application_runtime::record(format_args!("remote launch app=Some({app}) accepted={accepted}"));
}

static KEYPRESS: crate::local_lock::LocalLock<Option<[u8; 2]>> = crate::local_lock::LocalLock::new(None);

pub(crate) fn take_keypress() -> Option<[u8; 2]> {
    KEYPRESS.with(Option::take)
}

static POINTER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub(crate) fn take_pointer() -> Option<(u16,u16,u8)> {
    let value=POINTER.swap(0,Ordering::AcqRel);
    (value!=0).then(||((value>>16) as u16,value as u16,((value>>32)-1) as u8))
}


pub(crate) fn configure(launch: &crate::boot_launch::Verified) {
    if let (Some(peer), Some(key)) = (launch.journal_peer, launch.journal_key) {
        let mut boot_id = [0; 16];
        if crate::arch::entropy::fill(&mut boot_id).is_ok() {
            CONFIG.call_once(|| Config { port: peer.port, boot_id, key });
        }
    }
}

// Once a reboot is committed, bound the time allowed for the applications
// to drain. A responsive network owner must not extend a stalled shutdown.
fn renew_trial(now_ms: u64) -> bool {
    !reboot_requested() && crate::arch::renew_trial(now_ms.saturating_mul(1_000_000))
}

pub(crate) struct Session {
    config: &'static Config,
    challenge: Option<[u8; 32]>,
    request: Vec<u8>,
    output: Vec<u8>,
    sent: usize,
    deadline: u64,
    command: Option<u8>,
    pending_snapshot: Option<Vec<u8>>,
    pending_screenshot: Option<u8>,
}
struct ControlServer {
    config: &'static Config,
    listeners: Vec<Connection>,
    active: Vec<(Connection, Session)>,
    last_written: u64,
    last_written_ms: u64,
    last_quiet_report_ms: u64,
    last_energy: Option<(u64, u32, u32, u32, u32, u64, u64, u64)>,
    last_cpu_timers: Option<[u64; 16]>,
}

pub(crate) fn attach(net: &mut Network) {
    crate::native_http::install_tcp_state_machine(net);
    if let Some(config) = CONFIG.get() {
        net.install_service(alloc::boxed::Box::new(ControlServer {
            config, listeners: Vec::new(), active: Vec::new(),
            last_written: 0, last_written_ms: 0, last_quiet_report_ms: 0,
            last_energy: None, last_cpu_timers: None,
        }));
    }
}

static FAULT_PERSISTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

impl aluminos_network::RuntimeService for ControlServer {
    fn drive(&mut self, net: &mut Network, now: u64) -> u64 {
        let written = crate::boot_console::written_bytes();
        if written != self.last_written || self.last_written_ms == 0 {
            self.last_written = written;
            self.last_written_ms = now;
            self.last_quiet_report_ms = 0;
        } else if now > 30_000 && now.saturating_sub(self.last_written_ms) >= 2_000
            && now.saturating_sub(self.last_quiet_report_ms) >= 1_000
        {
            self.last_quiet_report_ms = now;
            let quiet_ms = now.saturating_sub(self.last_written_ms);
            let log_locked = crate::boot_console::is_locked();
            let console_busy = crate::application_runtime::console_is_busy();
            let (pkg_c, energy, units, perf_lim, hwp_tag, max_mhz, avg_mhz) = crate::arch::diag_power_telemetry();
            let (pp0, pp1, psys, _, pc2, pc6, tsc) = crate::arch::diag_power_domains();
            let (pkg_w, core_w, gpu_w, psys_w, pc2_pct, pc6_pct) = if units > 0 && units < 32 {
                let watts = self.last_energy.and_then(|(prev_ms, prev_e, prev_c, prev_g, prev_s, prev_pc2, prev_pc6, prev_tsc)| {
                    let dt_ms = now.saturating_sub(prev_ms);
                    let denom = dt_ms.checked_shl(u32::from(units))?;
                    if denom == 0 {
                        return None;
                    }
                    let calc = |cur: u32, prev: u32| -> u32 {
                        (u64::from(cur.wrapping_sub(prev)).saturating_mul(1000) / denom) as u32
                    };
                    let dtsc = tsc.wrapping_sub(prev_tsc).max(1);
                    let p2 = (pc2.wrapping_sub(prev_pc2).saturating_mul(100) / dtsc).min(100) as u32;
                    let p6 = (pc6.wrapping_sub(prev_pc6).saturating_mul(100) / dtsc).min(100) as u32;
                    Some((calc(energy, prev_e), calc(pp0, prev_c), calc(pp1, prev_g), calc(psys, prev_s), p2, p6))
                });
                self.last_energy = Some((now, energy, pp0, pp1, psys, pc2, pc6, tsc));
                watts.unwrap_or((0, 0, 0, 0, 0, 0))
            } else {
                (0, 0, 0, 0, 0, 0)
            };
            let cur_timers = crate::arch::diag_cpu_timers();
            let (top_tcpu, top_tdelta) = self.last_cpu_timers.map_or((0usize, 0u64), |prev| {
                let mut best = (0usize, 0u64);
                for i in 0..16 {
                    let d = cur_timers[i].wrapping_sub(prev[i]);
                    if d > best.1 {
                        best = (i, d);
                    }
                }
                best
            });
            self.last_cpu_timers = Some(cur_timers);
            if log_locked || console_busy {
                crate::boot_journal::record_reason(format_args!(
                    "console-stall quiet_ms={quiet_ms} log_locked={log_locked} console_busy={console_busy} pkg_c={pkg_c}"
                ));
            } else {
                let (tlb_busy, tlb_ep, tlb_unack, lazy, timers, tco_rem) = crate::arch::diag_stall_arch(now);
                let (gst, gseq, gpre, gpen) = crate::intel_memory::owner::diag_gpu();
                let (est, eops) = crate::ext4_service::diag_ext4();
                let fg = crate::browser_guest::FOREGROUND_TASK.state();
                let park = crate::browser_guest::FOREGROUND_TASK.last_park();
                let wrip = if crate::win64_runtime::status_summary().0 {
                    crate::arch::preemption::last_win64_rip()
                } else {
                    0
                };
                let cpu_count = crate::browser_smp::homes().cpu_count().max(1);
                let busy_cpu = (0..cpu_count.saturating_sub(1))
                    .find(|&c| (lazy & (1u64 << c)) == 0)
                    .unwrap_or(cpu_count - 1);
                let krip = crate::arch::preemption::last_preempt_rip(busy_cpu);
                let (pm, em, lm, pe, ee, le) = crate::arch::diag_tier_summary();
                crate::boot_console::try_journal_line(format_args!(
                    "AluminOS: diag-quiet q={quiet_ms}ms fg={fg} park={park:?} tlb=({tlb_busy},{tlb_ep},{tlb_unack:#x},{lazy:#x}) gpu=({gst},{gseq},{gpre},{gpen}) ext4=({est},{eops}) timers={timers}(c{top_tcpu}+{top_tdelta}) pkg={pkg_c}C/{pkg_w}W(c={core_w},g={gpu_w},s={psys_w},pc={pc2_pct}/{pc6_pct}%) mhz={max_mhz}/{avg_mhz}({pm}/{em}/{lm}) epp={pe:02x}/{ee:02x}/{le:02x} lim={perf_lim:#x} hwp={hwp_tag} tco={tco_rem}ms wrip={wrip:#x} kcpu={busy_cpu} krip={krip:#x}"
                ));
                self.last_written = crate::boot_console::written_bytes();
            }
        }
        if let Some((vector, pc, cr2)) = crate::arch::terminal_exception() {
            if !FAULT_PERSISTED.swap(true, Ordering::AcqRel) {
                crate::boot_journal::record_reason(format_args!(
                    "CPU exception vector={vector} rip={pc:#x} cr2={cr2:#x}"
                ));
                crate::boot_console::persist_for_reset();
            }
        }
        // Bound unauthenticated handshakes and response buffers. Each client
        // gets one protocol step per network poll, including watchdog renewals.
        const MAX_CLIENTS: usize = 8;
        // A smoltcp listener becomes the connection as soon as it receives a SYN.
        // Keep more than one available when several clients connect in the same poll.
        self.listeners.retain(|&id| {
            match net.state(id) {
                Ok(State::Connecting) => return true,
                Ok(State::Connected) => self.active.push((id, Session {
                    config: self.config, challenge: None, request: Vec::new(),
                    output: Vec::new(), sent: 0, deadline: now.saturating_add(5000), command: None, pending_snapshot: None, pending_screenshot: None,
                })),
                _ => { let _ = net.release(id); }
            }
            false
        });
        self.active.retain_mut(|(id, session)| {
            if session.step(net, *id, now).is_some() { return true; }
            let _ = net.release(*id);
            false
        });
        while self.listeners.len() + self.active.len() < MAX_CLIENTS {
            let Ok(listener) = net.listen(self.config.port) else { break };
            self.listeners.push(listener);
        }
        now.saturating_add(if self.active.is_empty() { 100 } else { 10 })
    }
}
impl Session {
    fn step(&mut self, net: &mut Network, id: Connection, now: u64) -> Option<()> {
        match net.state(id).ok()? {
            State::Connecting => return Some(()),
            State::Connected => (),
            State::Closing if self.command.is_some() => (),
            _ => return None,
        }
        if now >= self.deadline { return None; }
        if self.challenge.is_none() {
            let mut nonce = [0; 32];
            if crate::arch::entropy::fill(&mut nonce).is_err() {
                return Some(());
            }
            match net.write(id, nonce.to_vec()) {
                Ok(()) => {
                    self.challenge = Some(nonce);
                    self.deadline = now.saturating_add(5000);
                }
                Err(error) if matches!(error.error, aluminos_network::Error::WouldBlock) => {
                    return Some(());
                }
                Err(_) => return None,
            }
        }
        if self.command.is_some() && self.sent < self.output.len() {
            let end = self.sent.saturating_add(8192).min(self.output.len());
            let written = net.write_some(id, &self.output[self.sent..end]).ok()?;
            if written > 0 {
                self.sent += written;
                self.deadline = now.saturating_add(10_000);
            }
            return Some(());
        }
        if self.pending_snapshot.is_some() {
            return self.send_snapshot();
        }
        if let Some(op) = self.pending_screenshot {
            if let Some(bytes) = crate::browser_gpu::take_screenshot() {
                self.pending_screenshot = None;
                return self.respond(op, &bytes);
            }
            return Some(());
        }
        let bytes = match net.receive(id).ok()? {
            Received::Pending => return Some(()),
            Received::End => return None,
            Received::Bytes(bytes) => bytes,
        };
        if let Some(cmd) = self.command {
            if bytes == b"!" && cmd == 8 { reset_machine(); }
            if bytes == b"!" && matches!(cmd, 3 | 4) {
                if cmd == 3 { crate::system_power::request_reboot(); }
                else { crate::system_power::request_shutdown(); }
            }
            return None;
        }
        if self.request.len() + bytes.len() > 4+4096+32 { return None; }
        self.request.extend(bytes);
        let body = match *self.request.first()? { 14 => 6, 25 => 3, 27 => 9, 5 | 12 | 22 => 25, 11 => 17, 9 | 23 => 2, 10 => {
            if self.request.len()<4 {return Some(());}
            let size=u16::from_be_bytes([self.request[2],self.request[3]]) as usize;
            if size>4096 {return None;}
            4+size
        }, _ => 1 };
        if self.request.len() < body+32 { return Some(()); }
        let nonce = self.challenge?;
        let cmd = self.request[0];
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.config.key).ok()?;
        mac.update(b"AluminOS control request v1");
        mac.update(&nonce);
        mac.update(&self.request[..body]);
        mac.verify_slice(&self.request[body..]).ok()?;
        let payload = match cmd {
            1 => {
                let (foreground, dispatch_ms) = crate::application_runtime::foreground_status(now);
                let mut status=format!("network-owner=running monotonic_ms={now} ipv4={:?} foreground={foreground} dispatch_ms={dispatch_ms}\n",
                    net.ipv4_configuration().map(|c| c.address));
                if net.control_only() { status.push_str("network-mode=control-only\n"); }
                {
                    use core::fmt::Write;
                    writeln!(status,"foreground-task={}",crate::browser_guest::FOREGROUND_TASK.state()).ok();
                    if let Some(site) = crate::browser_guest::FOREGROUND_TASK.last_park() { writeln!(status,"foreground-last-park={site}").ok(); }
                    crate::browser_guest::wait_tracing::describe(&mut status);
                    let (frames,max_ns)=crate::browser_services::presented_input();
                    writeln!(status,"input-redraws-presented={frames} max-input-to-present-us={}",max_ns/1000).ok();
                    crate::browser_owner::describe_input(&mut status);
                    crate::wifi_network::describe_tx(&mut status);
                }
                status.into_bytes()
            }
            9 | 10 => {
                let app=self.request[1];
                let args=if cmd==10 {&self.request[4..body]} else {&[][..]};
                let known=matches!(app,1..=8);
                let valid=args.is_empty() || (app==1 && crate::application::BrowserUrl::from_browser_argument(args).is_some()) || (matches!(app,3|5|6|8) && args.last()==Some(&0) &&
                    args.iter().filter(|c| **c==0).count()<=29);
                let mut arguments = Vec::new();
                let reply: &[u8] = if !known || !valid {
                    b"invalid application or arguments\n"
                } else if arguments.try_reserve_exact(args.len()).is_err() {
                    b"busy\n"
                } else {
                    arguments.extend_from_slice(args);
                    LAUNCH.with(|slot| {
                        if slot.is_some() { return &b"busy\n"[..] }
                        *slot = Some((app, arguments));
                        &b"queued\n"[..]
                    })
                };
                if reply == b"queued\n" { crate::browser_guest::wake_foreground(); }
                reply.to_vec()
            }
            15 => {
                use core::fmt::Write;
                let trace=&crate::ux_trace::BUFFER;
                let mut output=format!("sequence={} dropped={}\n",trace.sequence.load(Ordering::Acquire),trace.dropped.load(Ordering::Relaxed));
                trace.recent_presents(160,|seq,display,frame,stamp| {
                    writeln!(output,"{seq} {display} {frame} {stamp}").expect("writing to string");
                });
                output.into_bytes()
            }
            16 => { crate::intel_application::sample_display(); b"requested Intel display samples\n".to_vec() }
            17 => {crate::usb_device::request_microphone_level(); b"requested microphone level\n".to_vec()}
            18 | 20 => {crate::usb_device::request_camera_frames(if cmd==18 {1} else {120}); b"requested camera frame\n".to_vec()}
            19 => {
                let mut samples=alloc::vec::Vec::with_capacity(256);
                crate::ux_trace::BUFFER.recent_input_latency(|ns|samples.push(ns));
                samples.sort_unstable();
                if samples.is_empty() { b"input redraw samples=0\n".to_vec() }
                else {
                    let n=samples.len();
                    let percentile=|p:usize| samples[(n*p).div_ceil(100)-1]/1000;
                    let mut route=alloc::vec::Vec::new();
                    let mut present=alloc::vec::Vec::new();
                    crate::ux_trace::BUFFER.recent_input_stages(|a,b|{route.push(a);present.push(b);});
                    route.sort_unstable();
                    present.sort_unstable();
                    let median_us=|v:&[u64]|v.get(v.len().saturating_sub(1)/2).map(|ns|ns/1000);
                    let mut ages = alloc::vec::Vec::new();
                    let mut scanout = alloc::vec::Vec::new();
                    crate::ux_trace::BUFFER.recent_input_scanout(|latency, age| { scanout.push(latency); ages.push(age); });
                    scanout.sort_unstable();
                    ages.sort_unstable();
                    format!("input-observation-to-frame-completion samples={n} p50_us={} p95_us={} max_us={} over_one_60hz_frame={} over_two_60hz_frames={} matched={} observation_to_routed_p50_us={:?} routed_to_complete_p50_us={:?} matched_input_outputs={} observation_to_display_stamp_p50_us={:?} display_stamp_to_observation_p50_us={:?}\n",
                        percentile(50),percentile(95),percentile(100),
                        n-samples.partition_point(|ns|*ns<=1_000_000_000/60),
                        n-samples.partition_point(|ns|*ns<=2_000_000_000/60),route.len(),median_us(&route),median_us(&present),ages.len(),median_us(&scanout),median_us(&ages)).into_bytes()
                }
            }
            13 => {
                use core::fmt::Write;
                let mut output = format!("monotonic_ms={now} ");
                crate::arch::describe_cpu_power(&mut output);
                if let Some(gt) = crate::intel_memory::request_power_sample() {
                    let _ = writeln!(output, "gt_sample_ns={} gt_actual_mhz={} gt_requested_mhz={} gt_limits={:#x} rc6_ticks={} mc6_ticks={} rc6_tick_ns=1280",
                        gt.time_ns, gt.actual_mhz, gt.requested_mhz, gt.limits, gt.rc6_ticks, gt.mc6_ticks);
                    let _ = writeln!(output, "intel_display dc={:#x} pw={:#x} dc5={} cdclk={:#x} mbus={:#x} dbuf={:#x} pmd_rsp={:#x} pmd_ctl={:#x} wm0={:#x} wm5={:#x} wm_sagv={:#x} sagv_lat={:#x} dp2={:#x} psr2={:#x} alpm={:#x} pkg_c_lat={:#x}",
                        gt.dc_state_en, gt.pwr_well_ctl2, gt.dc5_count, gt.cdclk_ctl, gt.mbus_ctl, gt.plane_buf_cfg,
                        gt.pmdemand_rsp, gt.pmdemand_ctl, gt.wm0, gt.wm5, gt.wm_sagv, gt.sagv_lat,
                        gt.dp2_ctl, gt.psr2_status, gt.alpm_ctl, gt.pkg_c_lat);
                }
                let (bl_up, bl_down, bl_ok, bl_err, bl_last_err) =
                    crate::intel::intel_backlight::diagnostics();
                let dytc = aluminos_acpi::pci::platform_profile_info();
                let _ = writeln!(
                    output,
                    "power_profile={} dytc_supported={} dytc_ver={} dytc_mode={} dytc_profile={} dytc_out={:#x} display_backlight available={} nits={} pct={} up={} down={} ok={} err={} last_err={:#x}",
                    crate::system_power::power_profile_name(crate::system_power::power_profile()),
                    u8::from(dytc.supported),
                    dytc.version,
                    dytc.mode_kind,
                    dytc.profile,
                    dytc.output,
                    u8::from(crate::intel::intel_backlight::is_available()),
                    crate::intel::intel_backlight::current_nits(),
                    crate::intel::intel_backlight::percent(),
                    bl_up,
                    bl_down,
                    bl_ok,
                    bl_err,
                    bl_last_err,
                );
                crate::acpi_guest::request_power_refresh();
                crate::browser_guest::wake_foreground();
                if let Some(acpi) = crate::acpi_guest::cached_power() {
                    let opt = |v: Option<u32>| -> i64 { v.map_or(-1, i64::from) };
                    let _ = writeln!(
                        output,
                        "acpi_power observed_ns={} ac_online={} bat_flags={} bat_unit={} bat_rate={} bat_rem={} bat_full={} bat_design={} bat_mv={} bat_design_mv={} bat_pct={} bat_cycles={} bat_rate_mw={} bat_rem_mwh={} bat_full_mwh={} bat_design_mwh={} tz_dk={} ec_attached={} ec_reads={} ec_errors={}",
                        acpi.observed_ns,
                        acpi.ac_online.map_or(-1, i64::from),
                        opt(acpi.battery_flags),
                        acpi.battery_power_unit.map_or(-1, i64::from),
                        opt(acpi.battery_present_rate),
                        opt(acpi.battery_remaining_capacity),
                        opt(acpi.battery_full_capacity),
                        opt(acpi.battery_design_capacity),
                        opt(acpi.battery_millivolts),
                        opt(acpi.battery_design_millivolts),
                        acpi.battery_percent.map_or(-1, i64::from),
                        opt(acpi.battery_cycle_count),
                        opt(acpi.battery_rate_mw),
                        opt(acpi.battery_remaining_mwh),
                        opt(acpi.battery_full_mwh),
                        opt(acpi.battery_design_mwh),
                        opt(acpi.hottest_zone_decikelvin),
                        acpi.ec_attached,
                        acpi.ec_reads,
                        acpi.ec_errors,
                    );
                }
                let nvme = crate::nvme_device::io_bytes();
                let ext4 = crate::ext4_channel::io_bytes();
                let _ = writeln!(
                    output,
                    "subsystems nvme_read_bytes={} nvme_written_bytes={} ext4_read_bytes={} ext4_written_bytes={} wifi_irq={}",
                    nvme.read,
                    nvme.written,
                    ext4.read,
                    ext4.written,
                    crate::wifi_network::irq_count(),
                );
                output.into_bytes()
            }
            7 => {
                let mut out = PCI.get().cloned().unwrap_or_default();
                net.describe_connections(&mut out).ok()?;
                crate::wifi_network::describe_tx(&mut out);
                crate::usb_device::describe(&mut out);
                crate::browser_owner::describe_input(&mut out);
                let _ = crate::ext4_channel::describe_io(&mut out);
                let _ = crate::nvme_device::describe_io(&mut out);
                crate::win64_runtime::describe_pumps(&mut out);
                out.into_bytes()
            }
            2 => {
                self.pending_snapshot = Some(vec![0; crate::boot_journal::SNAPSHOT_BYTES]);
                return self.send_snapshot();
            }
            22 => {
                let cursor = if self.request[9..25] == self.config.boot_id {
                    u64::from_be_bytes(self.request[1..9].try_into().ok()?)
                } else { 0 };
                let mut payload = vec![0; 32];
                payload[..16].copy_from_slice(&self.config.boot_id);
                let (oldest,next) = crate::ux_trace::BUFFER.video_events(cursor, |row| {
                    for word in row { payload.extend_from_slice(&word.to_le_bytes()); }
                });
                payload[16..24].copy_from_slice(&oldest.to_le_bytes());
                payload[24..32].copy_from_slice(&next.to_le_bytes());
                payload
            }
            23 => {
                let profile = self.request[1];
                if crate::system_power::set_power_profile(profile) {
                    format!("power_profile={}\n", crate::system_power::power_profile_name(profile)).into_bytes()
                } else {
                    b"invalid\n".to_vec()
                }
            }
            24 | 27 => {
                let region = (cmd == 27).then(|| core::array::from_fn(|i| {
                    u16::from_be_bytes([self.request[1 + i * 2], self.request[2 + i * 2]])
                }));
                crate::browser_gpu::request_screenshot(region);
                crate::browser_guest::wake_foreground();
                self.pending_screenshot = Some(cmd);
                self.deadline = now.saturating_add(10_000);
                return Some(());
            }
            21 => { crate::browser_guest::wait_tracing::arm(now); b"armed wait tracing for 120 seconds\n".to_vec() }
            3 if crate::system_power::can_reboot() => b"reboot\n".to_vec(),
            5 | 12 => {
                let cursor = if self.request[9..25] == self.config.boot_id {
                    u64::from_be_bytes(self.request[1..9].try_into().ok()?)
                } else { 0 };
                if let Some((vector, pc, cr2)) = crate::arch::terminal_exception() {
                    crate::boot_journal::record_reason(format_args!("CPU exception vector={vector} rip={pc:#x} cr2={cr2:#x}"));
                }
                let mut fault = [0; crate::boot_journal::FATAL_BYTES];
                let length = if cmd == 12 { crate::boot_journal::fatal_bytes(&mut fault) } else { 0 };
                let header = if cmd == 12 { 26 + length } else { 24 };
                let mut result = vec![0; header + 8192];
                // A busy console leaves the cursor unchanged. Other clients,
                // including watchdog renewals, must still get their turn.
                let (first, count) = crate::boot_console::try_read_since(cursor, &mut result[header..]).unwrap_or((cursor, 0));
                result[..8].copy_from_slice(&first.to_be_bytes());
                result[8..24].copy_from_slice(&self.config.boot_id);
                if cmd == 12 {
                    result[24..26].copy_from_slice(&(length as u16).to_be_bytes());
                    result[26..header].copy_from_slice(&fault[..length]);
                }
                result.truncate(header + count);
                result
            }
            6 if renew_trial(now) => b"renewed\n".to_vec(),
            11 => {
                let expected = &self.request[1..17];
                let same_boot = expected == [0;16] || expected == self.config.boot_id;
                let renewed = same_boot && renew_trial(now);
                let mut response = vec![u8::from(renewed)];
                response.extend_from_slice(&self.config.boot_id);
                response
            }
            28 => {
                if net.restrict_to_control(id).is_ok() { b"control-only\n".to_vec() }
                else { b"unavailable\n".to_vec() }
            }
            26 => {
                let (running, workers) = crate::win64_runtime::status_summary();
                let pid = crate::win64_multiprocess::primary_pid();
                if (running || workers != 0) && pid != 0 {
                    STOP_PID.store(pid, Ordering::Release);
                    crate::browser_guest::wake_foreground();
                    b"requested\n".to_vec()
                } else {
                    b"idle\n".to_vec()
                }
            }
            25 => {
                let (modifiers, key) = (self.request[1], self.request[2]);
                if modifiers > 15 || !matches!(key, 4..=56 | 58..=69 | 73..=82) { return None; }
                let queued = KEYPRESS.with(|slot| {
                    if slot.is_some() { return false; }
                    *slot = Some([modifiers, key]);
                    true
                });
                if queued {
                    crate::browser_guest::wake_foreground();
                    b"queued\n".to_vec()
                } else { b"busy\n".to_vec() }
            }
            14 => {
                let action=self.request[5];
                if action>2 {return None;}
                let coords=u32::from_be_bytes(self.request[1..5].try_into().ok()?);
                let word=(u64::from(action+1)<<32)|u64::from(coords);
                if POINTER.compare_exchange(0,word,Ordering::AcqRel,Ordering::Acquire).is_ok() {
                    crate::browser_guest::wake_foreground();
                    b"queued\n".to_vec()
                } else { b"busy\n".to_vec() }
            }
            8 if crate::system_power::can_reboot() => b"force-reset\n".to_vec(),
            4 => b"shutdown\n".to_vec(),
            _ => return None,
        };
        self.respond(cmd, &payload)
    }

    fn send_snapshot(&mut self) -> Option<()> {
        let buffer = self.pending_snapshot.as_mut()?;
        let Some(length) = crate::boot_console::try_snapshot(buffer) else { return Some(()); };
        let buffer = self.pending_snapshot.take()?;
        self.respond(2, &buffer[..length])
    }

    fn respond(&mut self, cmd: u8, payload: &[u8]) -> Option<()> {
        let nonce = self.challenge?;
        let length = (payload.len() as u32).to_be_bytes();
        self.output.extend(length);
        self.output.extend_from_slice(payload);
        let mut tag = Hmac::<Sha256>::new_from_slice(&self.config.key).ok()?;
        tag.update(b"AluminOS control response v1");
        tag.update(&nonce);
        tag.update(&[cmd]);
        tag.update(&self.output);
        self.output.extend(tag.finalize().into_bytes());
        self.command = Some(cmd);
        Some(())
    }
}
