//! Native TLS fixture evidence, composed with the existing display classifier.
use std::{fs, io, path::{Path, PathBuf}, process::{Child, Command, Stdio}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
pub const CPU: &str = "Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,rdrand=on,enforce";
pub const SMP_CPU:&str="Nehalem-v1,tcg-tsc-deadline=on,tcg-tsc-deadline-smp=on,tsc-deadline=on,tsc-frequency=1000000000,rdrand=on,enforce";
pub const DEVICE: &str = "virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=";
pub const MODULES: [(&str, &str); 3] = [("boot-time", "aluminos-time-v1"), ("https-root.der", "aluminos-https-root-v1"), ("https-nonce", "aluminos-https-nonce-v1")];
pub fn valid_nonce(nonce: &str) -> bool {
    nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub fn verify_https(serial: &str, server: &str, nonce: &str) -> Result<(), String> {
    verify_https_before(serial, server, nonce, crate::display::READY)
}
pub fn verify_owner_https(serial: &str, server: &str, nonce: &str) -> Result<(), String> {
    if serial.lines().filter(|line| *line == "AluminOS: SMP-HTTP-RECOVERY PASS failed=4 replacement=5 bytes=54").count() != 1 {
        return Err("missing HTTP manager recovery".into());
    }
    let suffix = format!("GET /aluminos host=aluminos.test nonce={nonce}\nRESPONSE 200 nonce={nonce}\nGET /smp-panic host=aluminos.test nonce={nonce}\nPARTIAL /smp-panic chunks=512 nonce={nonce}\n");
    let server = server.strip_suffix(&suffix).ok_or("missing actual owner panic request")?;
    verify_https_before(serial, server, nonce, "AluminOS: SMP-HTTP-OWNER PASS worker=2 owner=0 headers=1 bytes=54 finish=1 nested=true")
}
pub fn verify_worker_https(serial: &str, server: &str, nonce: &str) -> Result<(), String> {
    let suffix = format!("GET /smp-cancel host=aluminos.test nonce={nonce}\nPARTIAL /smp-cancel chunks=512 nonce={nonce}\nGET /smp-panic host=aluminos.test nonce={nonce}\nPARTIAL /smp-panic chunks=512 nonce={nonce}\n");
    let server = server.strip_suffix(&suffix).ok_or("missing live cancellation fixture evidence")?;
    verify_https_before(serial, server, nonce,
        "AluminOS: SMP-FOREIGN PASS owner=1 workers=2,3 archives=unchanged")
}
fn verify_https_before(serial: &str, server: &str, nonce: &str, finish: &str) -> Result<(), String> {
    if !valid_nonce(nonce) || !serial.ends_with('\n') { return Err("invalid HTTPS nonce/transcript".into()); }
    let expected = format!("AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={nonce}");
    let lines: Vec<_> = serial.lines().collect();
    let records: Vec<_> = lines.iter().enumerate().filter(|(_, l)| l.contains("HTTPS")).collect();
    let ready = lines.iter().position(|l| *l == finish).ok_or("missing completion marker")?;
    if records.len() != 1 || *records[0].1 != expected || records[0].0 >= ready {
        return Err("missing, conflicting or out-of-order native HTTPS result".into());
    }
    if server != format!("GET /aluminos host=aluminos.test nonce={nonce}\nRESPONSE 200 nonce={nonce}\n") {
        return Err("missing or conflicting actual HTTPS request/response".into());
    }
    Ok(())
}
pub fn prepare(directory: &Path) -> io::Result<()> {
    let result = Command::new("python3").args(["-c", include_str!("../https_fixture.py"), "prepare"]).arg(directory).output()?;
    if !result.status.success() { return Err(io::Error::other(format!("HTTPS certificate preparation failed: {}", String::from_utf8_lossy(&result.stderr)))); }
    Ok(())
}
pub fn write_modules(directory: &Path, fat: &Path) -> io::Result<()> {
    let root = fs::read(directory.join("https-root.der"))?;
    let nonce = fs::read_to_string(directory.join("https-nonce"))?;
    if root.is_empty() || root.len() > 16384 || !valid_nonce(&nonce) { return Err(io::Error::other("invalid HTTPS boot modules")); }
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs();
    fs::write(fat.join("boot-time"), seconds.to_le_bytes())?;
    fs::write(fat.join("https-root.der"), root)?;
    fs::write(fat.join("https-nonce"), nonce)
}
pub const SPEEDOMETER_ROOT: &str = "/home/crab/Projects/AluminOS-runs/speedometer-2.0-67c14ad5-complete01/Speedometer2.0";
pub const SPEEDOMETER_REVISION: &str = "67c14ad5dc159daa71b48d3a5a6d354edd87d7b2";
pub const SPEEDOMETER_MANIFEST: &str = "72aaeb45e871aacc65a3cc062254be8f6c23a4cb5f8e201f86292d18b8415c2f";
pub const SPEEDOMETER_SHARED_MANIFEST: &str = "2e4bafb8ad4ff50289f08294c0ac8c70cc197c8fd38a20da9613fe151d5ac2dd";
pub const SPEEDOMETER_URL: &str = "https://aluminos.test/speedometer/";
pub fn speedometer_ready(value:&serde_json::Value,pid:u32)->bool {
    value["pid"].as_u64()==Some(pid.into()) && value["root"]==SPEEDOMETER_ROOT
        && value["revision"]==SPEEDOMETER_REVISION && value["manifest_sha256"]==SPEEDOMETER_MANIFEST
        && value["files"]==563 && value["bind"]=="127.0.0.1:8443"
        && value["max_clients"]==4 && value["timeout_seconds"]==10
        && value["shared_files"]==1 && value["shared_manifest_sha256"]==SPEEDOMETER_SHARED_MANIFEST
}
pub struct Fixture { child: Child, directory: PathBuf }
impl Fixture {
    pub fn start(directory: &Path) -> io::Result<Self> { Self::start_mode(directory, "serve") }
    /// Browser may execute a long cooperative engine turn during TLS. Keep the
    /// real peer handshake bounded by the existing30s guest connection budget;
    /// the independent450s whole-browser clock/lifecycle gate remains unchanged.
    pub fn start_browser(directory: &Path) -> io::Result<Self> { Self::start_mode(directory, "serve_browser") }
    pub fn start_audio(directory:&Path)->io::Result<Self>{
        let codec=match std::env::var("ALUMINOS_AUDIO_CODEC") {
            Ok(value)=>value,Err(std::env::VarError::NotPresent)=>"wav".into(),
            Err(error)=>return Err(io::Error::other(error)),
        };
        if !matches!(codec.as_str(),"wav"|"flac") {return Err(io::Error::other("audio codec must be wav or flac"));}
        fs::write(directory.join("audio-codec"),format!("{codec}\n"))?;
        fs::write(directory.join("native-tone.flac"),include_bytes!("../fixtures/native-tone.flac"))?;
        Self::start_mode(directory,"serve_audio")
    }
    pub fn start_video(directory:&Path)->io::Result<Self>{
        fs::write(directory.join("native-motion.mp4"),include_bytes!("../fixtures/native-motion.mp4"))?;
        Self::start_mode(directory,"serve_video")
    }
    pub fn start_desktop_media(directory:&Path,origin:&str)->io::Result<Self>{
        crate::desktop_media::validate_origin(origin).map_err(io::Error::other)?;
        Self::start_mode_origin(directory,"serve_desktop_media",Some(crate::desktop_media::ORIGIN))
    }
    pub fn start_stress(directory: &Path) -> io::Result<Self> { Self::start_mode(directory, "serve_stress") }
    pub fn start_worker(directory: &Path) -> io::Result<Self> { Self::start_mode(directory, "serve_worker") }
    fn start_mode(directory: &Path, mode: &str) -> io::Result<Self> {Self::start_mode_origin(directory,mode,None)}
    fn start_mode_origin(directory:&Path,mode:&str,origin:Option<&str>)->io::Result<Self>{
        let ready = directory.join("ready");
        if ready.exists() { return Err(io::Error::other("fixture directory already used")); }
        let mut command=Command::new("python3");
        command.args(["-c", include_str!("../https_fixture.py"), mode]).arg(directory);
        if directory.join("ext4-profile-phase").exists(){
            fs::write(directory.join("ext4_profile.py"),include_bytes!("../ext4_profile.py"))?;
            command.env("PYTHONPATH",directory);
        }
        if matches!(mode,"serve_audio"|"serve_video") {command.env_remove("ALUMINOS_DERP_ORIGIN");}
        if let Some(origin)=origin {command.env_remove("ALUMINOS_DERP_ORIGIN").env("ALUMINOS_DERP_ORIGIN",origin);}
        let child = command.stdin(Stdio::null()).stdout(fs::File::create(directory.join("requests.log"))?)
            .stderr(fs::File::create(directory.join("server.stderr.log"))?).spawn()?;
        let mut fixture = Self { child, directory: directory.to_owned() };
        let started = Instant::now();
        loop {
            if fixture.child.try_wait()?.is_some() { return Err(io::Error::other("HTTPS fixture exited before readiness; see server.stderr.log")); }
            if fs::read_to_string(&ready).ok().as_deref() == Some(&format!("{}\n", fixture.child.id())) { return Ok(fixture); }
            if started.elapsed() > Duration::from_secs(5) { return Err(io::Error::other("HTTPS fixture readiness timeout")); }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    /// Owned official static server; authenticates all upstream bytes before bind.
    pub fn start_speedometer(server: &Path, directory: &Path) -> io::Result<Self> {
        if fs::read(server)? != include_bytes!("../../toolchains/speedometer-2.0/server.py") {
            return Err(io::Error::other("Speedometer server source changed since harness build"));
        }
        let root = Path::new(SPEEDOMETER_ROOT);
        let ready = directory.join("ready.json");
        if ready.exists() { return Err(io::Error::other("Speedometer log directory already used")); }
        fs::copy(server,directory.join("speedometer-server.py"))?;
        for name in ["prepared.json","files.sha256","shared-files.sha256"] {
            fs::copy(root.parent().unwrap().join(name),directory.join(name))?;
        }
        let page_load = std::env::var("ALUMINOS_PAGE_LOAD").ok().as_deref() == Some("1");
        let deadline_trace = std::env::var("ALUMINOS_DEADLINE_TRACE").ok().as_deref() == Some("1");
        fs::write(directory.join("speedometer-config.json"),serde_json::to_vec_pretty(&serde_json::json!({
            "url":SPEEDOMETER_URL,"root":SPEEDOMETER_ROOT,"revision":SPEEDOMETER_REVISION,
            "version":"2.0","enabled_suites":16,"total_steps":480,"start":"physical Start Test button",
            "iterations":10,"iterations_source":"unmodified upstream default",
            "default_timeout_seconds":120,"outcome":"unverified","server":server,"blank_page":page_load,
            "diagnostic_deadline_trace":deadline_trace,"official_score_eligible":!deadline_trace,
            "argv":[root,directory,directory]}))?)?;
        let pin = Command::new("sha256sum").arg(server).output()?;
        if !pin.status.success() { return Err(io::Error::other("server source hashing failed")); }
        fs::write(directory.join("speedometer-server.sha256"),pin.stdout)?;
        let mut command = Command::new("python3");
        command.arg(server).arg(root).arg(directory).arg(directory);
        if page_load { command.arg("--blank-page"); }
        if deadline_trace { command.arg("--deadline-trace"); }
        let child = command
            .stdin(Stdio::null()).stdout(fs::File::create(directory.join("server.stdout.log"))?)
            .stderr(fs::File::create(directory.join("server.stderr.log"))?).spawn()?;
        let mut fixture = Self { child,directory:directory.to_owned() };
        let started = Instant::now();
        loop {
            if fixture.child.try_wait()?.is_some() { return Err(io::Error::other("Speedometer server exited before authentication/readiness; see server.stderr.log")); }
            if let Ok(bytes) = fs::read(&ready) {
                if let Ok(record) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    if !speedometer_ready(&record,fixture.child.id())
                        || record["diagnostic_deadline_trace"].as_bool()!=Some(deadline_trace) {
                        return Err(io::Error::other("Speedometer readiness identity mismatch"));
                    }
                    fs::write(directory.join("speedometer-verification.json"),bytes)?;
                    return Ok(fixture);
                }
            }
            if started.elapsed() > Duration::from_secs(5) { return Err(io::Error::other("Speedometer authentication/readiness timeout")); }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn evidence(&mut self) -> io::Result<String> {
        if self.child.try_wait()?.is_some() { return Err(io::Error::other("HTTPS fixture exited during guest")); }
        fs::read_to_string(self.directory.join("requests.log"))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}

pub const CLOCK_BUDGET_SECONDS: u64 = 300;
pub const BROWSER_CLOCK_BUDGET_SECONDS: u64 = 450;
pub const CLOCK_ALLOWANCE_SECONDS: u64 = 2;
// One extra second covers flooring the paired realtime sample.
pub const CLOCK_WINDOW_SECONDS: u64 = CLOCK_BUDGET_SECONDS + CLOCK_ALLOWANCE_SECONDS + 1;

/// Pure acceptance predicate shared by the prelaunch and final evidence gates.
/// Dates are the actual leaf and CA [notBefore, notAfter] Unix seconds.
pub fn validate_clock_window(start: Duration, finish: Duration, elapsed: Duration, dates: &[[u64; 2]; 2]) -> Result<(), String> {
    validate_window(start,finish,elapsed,dates,CLOCK_BUDGET_SECONDS)
}
pub fn validate_browser_clock_window(start:Duration,finish:Duration,elapsed:Duration,dates:&[[u64;2];2])->Result<(),String> {
    validate_window(start,finish,elapsed,dates,BROWSER_CLOCK_BUDGET_SECONDS)
}
fn validate_window(start:Duration,finish:Duration,elapsed:Duration,dates:&[[u64;2];2],budget:u64)->Result<(),String> {
    if elapsed > Duration::from_secs(budget) {
        return Err(format!("network evidence exceeded {budget}-second stamp-to-finish budget"));
    }
    let stamp = start.as_secs();
    let upper = stamp.checked_add(budget+CLOCK_ALLOWANCE_SECONDS+1).ok_or("clock window overflow")?;
    if dates.iter().any(|[before, after]| *before > stamp || *after < upper) {
        return Err("leaf/CA validity does not cover complete finite clock window".into());
    }
    let predicted = start.checked_add(elapsed).ok_or("clock prediction overflow")?;
    let divergence = if finish >= predicted { finish - predicted } else { predicted - finish };
    if divergence > Duration::from_secs(CLOCK_ALLOWANCE_SECONDS)
        || finish < Duration::from_secs(stamp) || finish > Duration::from_secs(upper) {
        return Err("host realtime/monotonic divergence or out-of-window realtime".into());
    }
    Ok(())
}

pub fn certificate_dates(directory: &Path) -> io::Result<[[u64; 2]; 2]> {
    let result = Command::new("python3").args(["-c", include_str!("../https_fixture.py"), "dates"]).arg(directory).output()?;
    if !result.status.success() { return Err(io::Error::other(format!("certificate date decoding failed: {}", String::from_utf8_lossy(&result.stderr)))); }
    serde_json::from_slice(&result.stdout).map_err(io::Error::other)
}

/// Owned monotonic epoch and paired host realtime at the final FAT stamp.
/// Endpoint checks assume no intervening clock step that later reverses.
pub struct ClockWindow {
    monotonic: Instant,
    realtime: Duration,
    dates: [[u64; 2]; 2],
    budget:u64,
}
impl ClockWindow {
    pub fn stamp(dates: [[u64; 2]; 2]) -> io::Result<Self> {Self::with_budget(dates,CLOCK_BUDGET_SECONDS)}
    pub fn stamp_browser(dates:[[u64;2];2])->io::Result<Self> {Self::with_budget(dates,BROWSER_CLOCK_BUDGET_SECONDS)}
    fn with_budget(dates:[[u64;2];2],budget:u64)->io::Result<Self> {
        let monotonic = Instant::now();
        let realtime = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
        Ok(Self { monotonic, realtime, dates, budget })
    }
    pub fn seconds(&self) -> u64 { self.realtime.as_secs() }
    /// Always retain the measured samples and verdict, including rejected gates.
    pub fn check(&self, evidence: &Path, phase: &str) -> io::Result<()> {
        let finish = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
        let elapsed = self.monotonic.elapsed();
        let budget=self.budget;
        let result = validate_window(self.realtime, finish, elapsed, &self.dates,budget);
        let stamp = self.seconds();
        let upper = stamp.checked_add(budget+CLOCK_ALLOWANCE_SECONDS+1).ok_or_else(|| io::Error::other("clock window overflow"))?;
        fs::write(evidence, format!("phase={phase}\nstart-realtime-ns={}\nfinish-realtime-ns={}\nmonotonic-start=0-relative-owned-Instant\nmonotonic-finish-ns={}\nduration-ns={}\nbudget-seconds={budget}\ndivergence-allowance-seconds={CLOCK_ALLOWANCE_SECONDS}\nrounding-allowance-seconds=1\nwindow-start={stamp}\nwindow-end={upper}\nleaf-notBefore={}\nleaf-notAfter={}\nca-notBefore={}\nca-notAfter={}\nclock-premise=ADR0053-reset-relative-1GHz-no-TSC-writes\noperational-premise=no-host-clock-step-even-if-later-reversed\nresult={result:?}\n", self.realtime.as_nanos(), finish.as_nanos(), elapsed.as_nanos(), elapsed.as_nanos(), self.dates[0][0], self.dates[0][1], self.dates[1][0], self.dates[1][1]))?;
        result.map_err(io::Error::other)
    }
}

/// Additional network-only clock continuity gate over retained QMP JSONL.
/// The initial RESUME may arrive before or after cont's response.
pub fn verify_qmp_clock(transcript: &str) -> Result<(), String> {
    let (mut cont, mut resume, mut acknowledged, mut quit) = (false, false, false, false);
    let (mut pin_query, mut pin_ack) = (false, false);
    if !transcript.ends_with('\n') { return Err("truncated QMP clock evidence".into()); }
    for line in transcript.lines() {
        let value: serde_json::Value = serde_json::from_str(line).map_err(|e| format!("invalid QMP clock evidence: {e}"))?;
        if let Some(command) = value.get("host-command") {
            match command["execute"].as_str() {
                Some("cont") if !cont && (!pin_query || pin_ack) && command["id"] == "start" => cont = true,
                Some("query-cpus-fast") if !cont && !pin_query
                    && command == &serde_json::json!({"execute":"query-cpus-fast","id":"pin-cpus"}) => pin_query = true,
                Some("quit") if resume && acknowledged && !quit => quit = true,
                Some("qmp_capabilities" | "screendump") => (),
                _ => return Err("unexpected command in network QMP clock evidence".into()),
            }
        }
        // Read-only CPU discovery occurs while the VM is still stopped. The
        // pinning path independently authenticates TIDs/affinity before cont.
        if value["id"] == "pin-cpus" {
            if !pin_query || pin_ack || cont || value.get("error").is_some()
                || !value["return"].as_array().is_some_and(|cpus| !cpus.is_empty()) {
                return Err("unexpected pre-start CPU query acknowledgment".into());
            }
            pin_ack = true;
        }
        if value["id"] == "start" && value.get("return").is_some() {
            if !cont || acknowledged { return Err("unexpected cont acknowledgment".into()); }
            acknowledged = true;
        }
        match value["event"].as_str() {
            Some("RESUME") if cont && !resume && !quit => resume = true,
            Some("RESUME" | "RESET" | "SUSPEND" | "SUSPEND_DISK" | "WAKEUP" | "MIGRATION" | "MIGRATION_PASS" | "COLO_EXIT") => return Err("network clock discontinuity".into()),
            Some("STOP") if cont => return Err("network paused after cont".into()),
            _ => (),
        }
    }
    if !cont || !resume || !acknowledged { return Err("missing initial cont/RESUME evidence".into()); }
    Ok(())
}

/// Permit only the exact existing native input sequence, with every successful
/// acknowledgment, while preserving the network no-pause/no-second-resume gate.
pub fn verify_worker_qmp_clock(transcript: &str, nonce: &str) -> Result<(), String> {
    let mut filtered = String::new();
    let (mut resumed, mut started, mut quit) = (false, false, false);
    let mut request_seen = false;
    let mut input_complete = false;
    if !valid_nonce(nonce) { return Err("invalid worker clock nonce".into()); }
    let mut next = 0u8;
    let mut pending: Option<String> = None;
    if !transcript.ends_with('\n') { return Err("truncated worker QMP evidence".into()); }
    for line in transcript.lines() {
        let value: serde_json::Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if value["event"] == "RESUME" { resumed = true; }
        if value["id"] == "start" && value.get("return").is_some() { started = true; }
        if let Some(phase) = value.get("worker-network") {
            if value["nonce"] != nonce || !resumed || !started || quit { return Err("invalid worker gate evidence".into()); }
            match phase.as_str() {
                Some("request-pending") if !request_seen && next == 0 && pending.is_none() => request_seen = true,
                Some("input-complete") if request_seen && !input_complete && next == crate::input::COMMAND_COUNT && pending.is_none() => input_complete = true,
                _ => return Err("invalid worker gate order".into()),
            }
        }
        if let Some(cmd) = value.get("host-command") {
            if cmd["execute"] == "input-send-event" {
                if !resumed || !started || !request_seen || input_complete || quit || pending.is_some() || crate::input::command(next).as_ref() != Some(cmd) {
                    return Err("unexpected worker clock input command".into());
                }
                pending = Some(format!("input-action-{next}"));
                continue;
            }
            if cmd["execute"] == "quit" { quit = true; }
        }
        if value["id"].as_str().is_some_and(|id| id.starts_with("input-action-")) {
            if value["id"].as_str() != pending.as_deref() || value.get("return") != Some(&serde_json::json!({})) || value.get("error").is_some() {
                return Err("unexpected worker clock input acknowledgment".into());
            }
            pending = None;
            next += 1;
            continue;
        }
        filtered.push_str(line);
        filtered.push('\n');
    }
    if !request_seen || !input_complete || next != crate::input::COMMAND_COUNT || pending.is_some() { return Err("incomplete worker clock input sequence".into()); }
    verify_qmp_clock(&filtered)
}

pub fn verify_shared_https(serial: &str, server: &str, nonce: &str) -> Result<(), String> {
    verify_https_before(serial, server, nonce, "AluminOS: SMP-HTTP-OWNER PASS worker=0 owner=0 headers=1 bytes=54 finish=1 nested=true")
}


pub fn verify_stress_https(serial: &str, server: &str, nonce: &str) -> Result<(), String> {
    let mut baseline = String::new();
    let mut counts = [0usize; 5];
    let suites = ["TLS_AES_128_GCM_SHA256", "TLS_AES_256_GCM_SHA384", "TLS_CHACHA20_POLY1305_SHA256"];
    let mut overlap = 0;
    for line in server.lines() {
        if suites.iter().any(|suite| line == format!("TLS STRESS parallel=32 suite={suite} nonce={nonce}")) {
            overlap += 1;
            continue;
        }
        let records = [format!("GET /stress host=aluminos.test nonce={nonce}"),
            format!("STRESS RESPONSE 200 nonce={nonce}"),
            format!("GET /stress-cancel host=aluminos.test nonce={nonce}"),
            format!("PARTIAL /stress-cancel chunks=512 nonce={nonce}"),
            format!("PENDING nonce={nonce}")];
        if let Some(i) = records.iter().position(|record| record == line) { counts[i] += 1; }
        else { baseline.push_str(line); baseline.push('\n'); }
    }
    if overlap != 1 { return Err("missing or ambiguous TLS concurrency evidence".into()); }
    if counts[..4] != [8971,8971,997,997] || counts[4] > 32 {
        return Err(format!("incomplete actual stress HTTPS requests: {counts:?}"));
    }
    verify_https_before(serial, &baseline, nonce,
        "AluminOS: SMP-HTTP-OWNER PASS worker=2 owner=0 headers=1 bytes=54 finish=1 nested=true")
}
