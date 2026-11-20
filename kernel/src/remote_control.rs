//! One authenticated diagnostics connection on the runtime network owner.
use alloc::{format, vec, vec::Vec};
use aluminos_network::{Connection, Network, Received, State};
use core::sync::atomic::{AtomicBool, Ordering};
use hmac::{Hmac, Mac};
use sha2::Sha256;

static PCI: spin::Once<alloc::string::String> = spin::Once::new();
pub(crate) fn inventory(functions: &[aluminos_pci::Function]) {
    use core::fmt::Write;
    PCI.call_once(|| {
        let mut out = alloc::string::String::new();
        for f in functions {
            let a = f.address;
            writeln!(out, "pci {:04x}:{:02x}:{:02x}.{} {:04x}:{:04x} class={:02x}{:02x}{:02x}",
                a.segment, a.bus, a.device(), a.function(), f.vendor_id, f.device_id, f.class, f.subclass, f.programming_interface).ok();
        }
        out
    });
}
struct Config {
    port: u16,
    boot_id: [u8; 16],
    key: [u8; 32],
    #[cfg(target_arch="x86_64")]
    reset: Option<(u16, u8)>,
    #[cfg(target_arch="aarch64")]
    reset: Option<bool>,
}
static CONFIG: spin::Once<Config> = spin::Once::new();
#[cfg(feature="test-browser-shell")]
static LAUNCH: spin::Mutex<Option<(u8,Vec<u8>)>> = spin::Mutex::new(None);

#[cfg(feature="test-browser-shell")]
pub(crate) fn dispatch_launch() {
    let Some((app,arguments)) = LAUNCH.lock().take() else {return;};
    let accepted = match app {
        1 => {
            unsafe extern "C" { fn aluminos_desktop_launch_browser(url: *const u8, length: usize) -> bool; }
            let url = arguments.strip_suffix(&[0]).unwrap_or(&arguments);
            unsafe { aluminos_desktop_launch_browser(url.as_ptr(), url.len()) }
        }
        2 => crate::shell_native::aluminos_shell_open_application_v1(1) != 0,
        #[cfg(feature="test-browser-skia")]
        3 => crate::desktop_window::launch_vkquake(&arguments),
        #[cfg(feature="test-browser-skia")]
        4 => crate::desktop_window::launch_camera(),
        _ => return,
    };
    crate::application_runtime::record(format_args!("remote launch app=Some({app}) accepted={accepted}"));
}

#[cfg(feature="test-browser-shell")]
static POINTER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[cfg(feature="test-browser-shell")]
pub(crate) fn take_pointer() -> Option<(u16,u16,u8)> {
    let value=POINTER.swap(0,Ordering::AcqRel);
    (value!=0).then(||((value>>16) as u16,value as u16,((value>>32)-1) as u8))
}

static REBOOT: AtomicBool = AtomicBool::new(false);

pub(crate) fn configure(launch: &crate::boot_launch::Verified, fadt: &[u8]) {
    if let (Some(peer), Some(key)) = (launch.journal_peer, launch.journal_key) {
        #[cfg(target_arch="x86_64")]
        let reset = crate::arch::reset_port(fadt).ok();
        #[cfg(target_arch="aarch64")]
        let reset = aluminos_acpi::parse_psci(fadt).ok().filter(|p| p.compliant).map(|p| p.use_hvc);
        let mut boot_id = [0; 16];
        if crate::arch::entropy::fill(&mut boot_id).is_ok() {
            CONFIG.call_once(|| Config { port: peer.port, boot_id, key, reset });
        }
    }
}
pub(crate) fn reboot_requested() -> bool { REBOOT.load(Ordering::Acquire) }

// Once a reboot is committed, bound the time allowed for the applications
// to drain. A responsive network owner must not extend a stalled shutdown.
#[cfg(target_arch="x86_64")]
fn renew_trial(now_ms: u64) -> bool {
    !reboot_requested() && crate::arch::tco::renew(now_ms.saturating_mul(1_000_000))
}

pub(crate) fn finish_shutdown() {
    if reboot_requested() { reset_machine(); }
}

pub(crate) fn reset_machine() {
    if let Some(reset) = CONFIG.get().and_then(|cfg| cfg.reset) {
        // The firmware conduit was validated during discovery.
        #[cfg(target_arch="x86_64")]
        unsafe { crate::arch::firmware_reset(reset.0, reset.1) };
        #[cfg(target_arch="aarch64")]
        unsafe { crate::arch::psci_power(reset, 0x84000009) };
    }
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
}
struct ControlServer {
    config: &'static Config,
    listeners: Vec<Connection>,
    active: Vec<(Connection, Session)>,
}

pub(crate) fn attach(net: &mut Network) {
    if let Some(config) = CONFIG.get() {
        net.install_service(alloc::boxed::Box::new(ControlServer {
            config, listeners: Vec::new(), active: Vec::new(),
        }));
    }
}

impl aluminos_network::RuntimeService for ControlServer {
    fn drive(&mut self, net: &mut Network, now: u64) -> u64 {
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
                    output: Vec::new(), sent: 0, deadline: 0, command: None, pending_snapshot: None,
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
        if self.challenge.is_none() {
            let mut nonce = [0; 32];
            crate::arch::entropy::fill(&mut nonce).ok()?;
            net.write(id, nonce.to_vec()).ok()?;
            self.challenge = Some(nonce);
            self.deadline = now.saturating_add(5000);
        }
        if now >= self.deadline { return None; }
        if self.command.is_some() && self.sent < self.output.len() {
            self.sent += net.write_some(id, &self.output[self.sent..]).ok()?;
            return Some(());
        }
        if self.pending_snapshot.is_some() {
            return self.send_snapshot();
        }
        let bytes = match net.receive(id).ok()? {
            Received::Pending => return Some(()),
            Received::End => return None,
            Received::Bytes(bytes) => bytes,
        };
        if let Some(cmd) = self.command {
            if bytes == b"!" && cmd == 8 { reset_machine(); }
            if bytes == b"!" && matches!(cmd, 3 | 4) {
                REBOOT.store(cmd == 3, Ordering::Release);
                crate::system_power::request_shutdown();
            }
            return None;
        }
        if self.request.len() + bytes.len() > 4+4096+32 { return None; }
        self.request.extend(bytes);
        let body = match *self.request.first()? { 14 => 6, 5 | 12 => 25, 11 => 17, 9 => 2, 10 => {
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
                #[cfg(feature="test-browser")]
                let (foreground, dispatch_ms) = crate::application_runtime::foreground_status(now);
                #[cfg(not(feature="test-browser"))]
                let (foreground, dispatch_ms) = ("not-started", 0u64);
                let mut status=format!("network-owner=running monotonic_ms={now} ipv4={:?} foreground={foreground} dispatch_ms={dispatch_ms}\n",
                    net.ipv4_configuration().map(|c| c.address));
                #[cfg(feature="test-browser")]
                {
                    use core::fmt::Write;
                    writeln!(status,"foreground-task={}",crate::browser_guest::FOREGROUND_TASK.state()).ok();
                    if let Some(site) = crate::browser_guest::FOREGROUND_TASK.last_park() { writeln!(status,"foreground-last-park={site}").ok(); }
                    #[cfg(target_arch="x86_64")]
                    crate::browser_guest::wait_tracing::describe(&mut status);
                    let (frames,max_ns)=crate::browser_services::presented_input();
                    writeln!(status,"input-redraws-presented={frames} max-input-to-present-us={}",max_ns/1000).ok();
                }
                status.into_bytes()
            }
            #[cfg(feature="test-browser-shell")]
            9 | 10 => {
                let app=self.request[1];
                let args=if cmd==10 {&self.request[4..body]} else {&[][..]};
                let known=(app==4 && cfg!(feature="test-browser-skia")) || matches!(app,1|2) || (app==3 && cfg!(feature="test-vkquake"));
                let valid=args.is_empty() || (app==1 && crate::application::BrowserUrl::from_browser_argument(args).is_some()) || (app==3 && args.last()==Some(&0) &&
                    args.iter().filter(|c| **c==0).count()<=29);
                let mut slot=LAUNCH.lock();
                if !known || !valid {b"invalid application or arguments\n".to_vec()}
                else if slot.is_some() {b"busy\n".to_vec()}
                else {*slot=Some((app,args.to_vec())); b"queued\n".to_vec()}
            }
            #[cfg(feature="test-browser-shell")]
            15 => {
                use core::fmt::Write;
                let trace=&crate::ux_trace::BUFFER;
                let mut output=format!("sequence={} dropped={}\n",trace.sequence.load(Ordering::Acquire),trace.dropped.load(Ordering::Relaxed));
                trace.recent_presents(160,|seq,display,frame,stamp| {
                    writeln!(output,"{seq} {display} {frame} {stamp}").expect("writing to string");
                });
                output.into_bytes()
            }
            #[cfg(feature="test-vkquake")]
            16 => { crate::intel_application::sample_display(); b"requested Intel display samples\n".to_vec() }
            #[cfg(all(feature="test-input",feature="test-browser-smp"))]
            17 => {crate::usb_device::request_microphone_level(); b"requested microphone level\n".to_vec()}
            #[cfg(all(feature="test-input",feature="test-browser-smp"))]
            18 | 20 => {crate::usb_device::request_camera_frames(if cmd==18 {1} else {120}); b"requested camera frame\n".to_vec()}
            #[cfg(feature="test-browser-shell")]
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
                #[cfg(all(target_arch="x86_64",feature="test-smp-host"))]
                let sample = crate::arch::package_energy::sample();
                #[cfg(not(all(target_arch="x86_64",feature="test-smp-host")))]
                let sample: Option<(u32, u8)> = None;
                let mut output = match sample {
                    Some((ticks, exponent)) => format!("monotonic_ms={now} package_energy_ticks={ticks} energy_unit_exponent={exponent} counter_bits=32\n"),
                    None => format!("monotonic_ms={now} package_energy=unavailable\n"),
                };
                #[cfg(all(target_arch="x86_64",feature="test-smp-host"))]
                for (cpu, request) in crate::arch::hwp::requests() {
                    use core::fmt::Write;
                    let _ = writeln!(output, "cpu={cpu} hwp_min={} hwp_max={} hwp_desired={} hwp_epp={}",
                        request as u8, (request >> 8) as u8, (request >> 16) as u8, (request >> 24) as u8);
                }
                #[cfg(all(target_arch="x86_64",feature="test-smp-host"))]
                {
                    use core::fmt::Write;
                    let generation = crate::arch::hwp::request_activity();
                    let hz = crate::arch::smp::counter_frequency();
                    let _ = writeln!(output, "cpu_sample_request={generation} tsc_hz={}", hz.unwrap_or(0));
                    for (cpu, sample) in crate::arch::hwp::activity() {
                        let _ = writeln!(output, "cpu={cpu} generation={} tsc={} aperf={} mperf={}",
                            sample.generation, sample.tsc, sample.aperf, sample.mperf);
                    }
                }
                if let Some(gt) = crate::intel_memory::request_power_sample() {
                    use core::fmt::Write;
                    let _ = writeln!(output, "gt_sample_ns={} gt_actual_mhz={} gt_requested_mhz={} gt_limits={:#x} rc6_ticks={} rc6_tick_ns=1280",
                        gt.time_ns, gt.actual_mhz, gt.requested_mhz, gt.limits, gt.rc6_ticks);
                }
                output.into_bytes()
            }
            7 => {
                let mut out = PCI.get().cloned().unwrap_or_default();
                net.describe_connections(&mut out).ok()?;
                #[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]
                crate::wifi_network::describe_tx(&mut out);
                #[cfg(all(feature="test-input",feature="test-browser-smp"))]
                crate::usb_device::describe(&mut out);
                #[cfg(feature="native-ext4")]
                let _ = crate::ext4_channel::describe_io(&mut out);
                #[cfg(not(feature="test-memory"))]
                let _ = crate::nvme_device::describe_io(&mut out);
                out.into_bytes()
            }
            2 => {
                self.pending_snapshot = Some(vec![0; crate::boot_journal::SNAPSHOT_BYTES]);
                return self.send_snapshot();
            }
            #[cfg(all(feature="test-browser",target_arch="x86_64"))]
            21 => { crate::browser_guest::wait_tracing::arm(now); b"armed wait tracing for 120 seconds\n".to_vec() }
            3 if self.config.reset.is_some() => b"reboot\n".to_vec(),
            5 | 12 => {
                let cursor = if self.request[9..25] == self.config.boot_id {
                    u64::from_be_bytes(self.request[1..9].try_into().ok()?)
                } else { 0 };
                #[cfg(target_arch="x86_64")]
                if let Some((vector, pc, cr2)) = crate::arch::faults::terminal_exception() {
                    crate::boot_journal::record_reason(format_args!("CPU exception vector={vector} rip={pc:#x} cr2={cr2:#x}"));
                }
                let mut fault = [0;512];
                let length = if cmd == 12 { crate::boot_journal::fatal_bytes(&mut fault) } else { 0 };
                let header = if cmd == 12 { 26 + length } else { 24 };
                let mut result = vec![0; header + 8192];
                // A busy console leaves the cursor unchanged. Other clients,
                // including watchdog renewals, must still get their turn.
                let (first, count) = crate::board::console_try_read_since(cursor, &mut result[header..]).unwrap_or((cursor, 0));
                result[..8].copy_from_slice(&first.to_be_bytes());
                result[8..24].copy_from_slice(&self.config.boot_id);
                if cmd == 12 {
                    result[24..26].copy_from_slice(&(length as u16).to_be_bytes());
                    result[26..header].copy_from_slice(&fault[..length]);
                }
                result.truncate(header + count);
                result
            }
            #[cfg(target_arch="x86_64")]
            6 if renew_trial(now) => b"renewed\n".to_vec(),
            #[cfg(target_arch="x86_64")]
            11 => {
                let expected = &self.request[1..17];
                let same_boot = expected == [0;16] || expected == self.config.boot_id;
                let renewed = same_boot && renew_trial(now);
                let mut response = vec![u8::from(renewed)];
                response.extend_from_slice(&self.config.boot_id);
                response
            }
            #[cfg(feature="test-browser-shell")]
            14 => {
                let action=self.request[5];
                if action>2 {return None;}
                let coords=u32::from_be_bytes(self.request[1..5].try_into().ok()?);
                let word=(u64::from(action+1)<<32)|u64::from(coords);
                if POINTER.compare_exchange(0,word,Ordering::AcqRel,Ordering::Acquire).is_ok() {
                    b"queued\n".to_vec()
                } else { b"busy\n".to_vec() }
            }
            8 if self.config.reset.is_some() => b"force-reset\n".to_vec(),
            4 => b"shutdown\n".to_vec(),
            _ => return None,
        };
        self.respond(cmd, &payload)
    }

    fn send_snapshot(&mut self) -> Option<()> {
        let buffer = self.pending_snapshot.as_mut()?;
        let Some(length) = crate::board::console_try_snapshot(buffer) else { return Some(()); };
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
