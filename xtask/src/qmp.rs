//! Synchronous nonblocking QMP pump. QEMU starts stopped so no guest event can
//! precede capability negotiation; the same loop owns events and the deadline.
use crate::{
    display::{self, DisplayEvidence},
    input::{self, InputEvidence},
    text::{self, TextEvidence},
    Arch, Completion, Lifecycle,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixListener},
    path::Path,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// QMP readiness wakes negotiation and replies immediately. The bounded wait
// retains deadlines and checks of serial output, which is a regular file.
// POLLHUP/ERR also wake the pump, which owns transport lifecycle validation.
fn wait_for_qmp(stream: &impl AsRawFd) -> io::Result<()> {
    let mut fd = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one initialized, writable pollfd; the borrowed stream keeps its
    // descriptor alive throughout this synchronous call. No pointer is retained.
    if unsafe { libc::poll(&mut fd, 1, 10) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted { return Err(error); }
    }
    Ok(())
}

fn parse_pinning(spec:&str)->io::Result<(Vec<usize>,usize)>{
    let (cores,io)=spec.split_once(':').ok_or_else(||io::Error::other("pinning must be cpu[,cpu...]:io"))?;
    let cpus:Vec<usize>=cores.split(',').map(str::parse).collect::<Result<_,_>>().map_err(|_|io::Error::other("invalid vCPU core"))?;
    let io=io.parse::<usize>().map_err(|_|io::Error::other("invalid I/O core"))?;
    if !matches!(cpus.len(),1|4) || cpus.contains(&io) || cpus.iter().enumerate().any(|(i,c)|cpus[..i].contains(c)){
        return Err(io::Error::other("pinning requires one or four distinct vCPU cores and separate I/O core"));
    }
    Ok((cpus,io))
}

fn cpu_observation(selector:Option<&str>,input_latency:bool)->io::Result<bool>{
    match selector {
        None|Some("0")=>Ok(false),
        Some("1") if input_latency=>Ok(true),
        _=>Err(io::Error::other("CPU observation requires explicit input-latency diagnostic selector1")),
    }
}
fn observed_cpu(value:&Value)->io::Result<u32>{
    let cpus=value["return"].as_array().ok_or_else(||io::Error::other("missing QMP CPU array"))?;
    if cpus.len()!=1 || cpus[0]["cpu-index"].as_u64()!=Some(0) {
        return Err(io::Error::other("CPU observation requires unique actual vCPU0"));
    }
    let tid=cpus[0]["thread-id"].as_u64().filter(|&n|n>0 && n<=i32::MAX as u64)
        .ok_or_else(||io::Error::other("invalid actual vCPU thread identity"))?;
    Ok(tid as u32)
}

#[derive(Default)]
struct Protocol {
    buffer: Vec<u8>,
    stage: u8,
    lifecycle: Lifecycle,
    display: bool,
    evidence: DisplayEvidence,
    pending: Option<String>,
    shot_done: bool,
    input_ack: Option<String>,
    pin_before_start: bool,
    observe_before_start: bool,
    cpu_reply: Option<Value>,
}
impl Protocol {
    fn message(&mut self, value: Value) -> io::Result<Option<Value>> {
        if value.get("error").is_some() {
            return Err(io::Error::other(format!("QMP error: {value}")));
        }
        if let Some(event) = value.get("event").and_then(Value::as_str) {
            match event {
                "SHUTDOWN" => {
                    if self.display
                        && (!self.evidence.quit_requested || value["data"]["guest"] != false)
                    {
                        self.lifecycle.rejected_event = true;
                    }
                    self.lifecycle.shutdowns.push(
                        value["data"]["reason"]
                            .as_str()
                            .unwrap_or("missing-reason")
                            .into(),
                    );
                }
                "RESET" | "GUEST_PANICKED" | "GUEST_CRASHLOADED" => {
                    self.lifecycle.rejected_event = true
                }
                _ => (),
            }
            return Ok(None);
        }
        if self.stage == 3
            && self.pending.as_deref() == value["id"].as_str()
            && self.pending.is_some()
            && value.get("return").is_some()
        {
            if self.pending.as_deref() == Some("display-quit") && value.get("return") != Some(&json!({})) {
                return Err(io::Error::other("malformed QMP quit acknowledgement"));
            }
            let id = self.pending.take().unwrap();
            if id == "display-quit" {
                self.evidence.quit_acknowledged = true;
            } else if id.starts_with("input-") || id.starts_with("text-") {
                self.input_ack = Some(id);
            } else {
                self.shot_done = true;
            }
            return Ok(None);
        }
        match self.stage {
            0 if value.get("QMP").is_some() => {
                self.stage = 1;
                Ok(Some(json!({"execute":"qmp_capabilities", "id":"caps"})))
            }
            1 if value["id"] == "caps" && value.get("return").is_some() => {
                if self.pin_before_start || self.observe_before_start {
                    self.stage=4;
                    Ok(Some(json!({"execute":"query-cpus-fast","id":if self.pin_before_start {"pin-cpus"}else{"observe-cpus"}})))
                } else {
                    self.stage = 2;
                    Ok(Some(json!({"execute":"cont", "id":"start"})))
                }
            }
            4 if value["id"] == (if self.pin_before_start {"pin-cpus"}else{"observe-cpus"}) && value["return"].is_array() => {
                if self.observe_before_start {observed_cpu(&value)?;}
                self.cpu_reply=Some(value);self.stage=if self.pin_before_start {5}else{6};Ok(None)
            }
            2 if value["id"] == "start" && value.get("return").is_some() => {
                self.stage = 3;
                Ok(None)
            }
            _ => Err(io::Error::other(format!(
                "unexpected QMP response: {value}"
            ))),
        }
    }
    fn send(
        stream: &mut (impl Read + Write),
        log: &mut fs::File,
        command: &Value,
    ) -> io::Result<()> {
        // Preserve outbound commands alongside the raw inbound QMP records.
        writeln!(log, "{}", json!({"host-command": command}))?;
        let mut bytes = serde_json::to_vec(command)?;
        bytes.push(b'\n');
        stream.write_all(&bytes)
    }
    fn pump(&mut self, stream: &mut (impl Read + Write), log: &mut fs::File) -> io::Result<()> {
        // Bound each turn even if a broken peer streams forever. Neither reads
        // nor writes can block the process deadline.
        for _ in 0..16 {
            let mut bytes = [0; 4096];
            let n = match stream.read(&mut bytes) {
                Ok(0) => {
                    if !self.buffer.is_empty() {
                        log.write_all(&self.buffer)?;
                        return Err(io::Error::other("truncated QMP JSON"));
                    }
                    return Ok(());
                }
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                // QEMU may reset its socket after acknowledging our display quit.
                // This ends transport only after the explicit host-quit lifecycle.
                // A diagnostic scanout need not be visually accepted to close QMP;
                // classifiers independently check scanout, exit and deadline.
                Err(e)
                    if e.kind() == io::ErrorKind::ConnectionReset
                        && self.display
                        && self.stage == 3
                        && self.evidence.quit_requested
                        && self.evidence.quit_acknowledged
                        && !self.lifecycle.rejected_event
                        && self.lifecycle.shutdowns == ["host-qmp-quit"]
                        && self.pending.is_none()
                        && self.buffer.is_empty() =>
                {
                    return Ok(())
                }
                Err(e) => return Err(e),
            };
            self.buffer.extend_from_slice(&bytes[..n]);
            while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<_> = self.buffer.drain(..=end).collect();
                log.write_all(&line)?;
                let value: Value = serde_json::from_slice(&line)?;
                if let Some(command) = self.message(value)? {
                    Self::send(stream, log, &command)?;
                }
            }
            if self.buffer.len() > 65536 {
                return Err(io::Error::other("oversized QMP message"));
            }
        }
        Ok(())
    }
}

pub fn run_qmp(
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
) -> io::Result<(Completion, Lifecycle)> {
    run_inner(cmd, timeout, log_path, None, None, None, false)
        .map(|(completion, lifecycle, _, _, _)| (completion, lifecycle))
}

pub fn run_display_qmp(
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
    serial: &Path,
    screenshot: &Path,
) -> io::Result<(Completion, Lifecycle, DisplayEvidence)> {
    run_inner(
        cmd,
        timeout,
        log_path,
        Some((serial, screenshot)),
        None,
        None,
        false,
    )
    .map(|(completion, lifecycle, display, _, _)| (completion, lifecycle, display))
}

/// Native input acceptance, sharing the display/lifecycle QMP pump.
/// Baseline and final must be distinct artifact paths.
pub fn run_input_qmp(
    _arch: Arch,
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
    serial: &Path,
    baseline: &Path,
    screenshot: &Path,
) -> io::Result<(Completion, Lifecycle, DisplayEvidence, InputEvidence)> {
    if baseline == screenshot {
        return Err(io::Error::other(
            "input requires distinct baseline/final paths",
        ));
    }
    run_inner(
        cmd,
        timeout,
        log_path,
        Some((serial, screenshot)),
        Some(baseline),
        None,
        false,
    )
    .map(|(completion, lifecycle, display, input, _)| (completion, lifecycle, display, input))
}

/// Fixed-home network gate reuses actual input actions and scanout inspection.
pub fn run_worker_network_qmp(cmd: &mut Command, timeout: Duration, log_path: &Path,
    serial: &Path, baseline: &Path, screenshot: &Path)
    -> io::Result<(Completion, Lifecycle, DisplayEvidence, InputEvidence)> {
    if baseline == screenshot { return Err(io::Error::other("distinct input captures required")); }
    run_inner(cmd, timeout, log_path, Some((serial, screenshot)), Some(baseline),
        None, true)
        .map(|(c,l,d,i,_)| (c,l,d,i))
}

/// Text acceptance uses the same reader, lifecycle and deadline as input/display.
pub fn run_text_qmp(
    arch: Arch,
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
    serial: &Path,
    baseline: &Path,
    preedit: &Path,
    screenshot: &Path,
) -> io::Result<(Completion, Lifecycle, DisplayEvidence, TextEvidence)> {
    if arch != Arch::X86_64
        || baseline == preedit
        || baseline == screenshot
        || preedit == screenshot
    {
        return Err(io::Error::other(
            "text requires x86 and distinct baseline/preedit/final paths",
        ));
    }
    run_inner(
        cmd,
        timeout,
        log_path,
        Some((serial, screenshot)),
        Some(baseline),
        Some(preedit),
        false,
    )
    .map(|(completion, lifecycle, display, _, text)| (completion, lifecycle, display, text))
}

fn check_text(path: &Path, phase: &str, log_path: &Path, timeout: Duration) -> io::Result<bool> {
    let log = fs::File::create(log_path.with_file_name(format!("text-{phase}-check.txt")))?;
    let source = format!(
        "ns={{'__name__':'ppm_parser'}}\nexec({}, ns)\nparse=ns['parse']\n{}",
        serde_json::to_string(include_str!("../../scripts/test-display.py"))?,
        include_str!("../../scripts/test-text.py"),
    );
    let completion = crate::run_bounded(
        Command::new("python3")
            .args(["-c", &source])
            .arg(path)
            .arg(phase)
            .stdout(log.try_clone()?)
            .stderr(log),
        timeout,
    )?;
    Ok(!completion.timed_out && completion.status.success())
}

fn check_input(path: &Path, phase: &str, log_path: &Path, timeout: Duration) -> io::Result<bool> {
    let log = fs::File::create(log_path.with_file_name(format!("input-{phase}-check.txt")))?;
    let source = format!(
        "ns={{'__name__':'ppm_parser'}}\nexec({}, ns)\nparse=ns['parse']\n{}",
        serde_json::to_string(include_str!("../../scripts/test-display.py"))?,
        include_str!("../../scripts/test-input.py"),
    );
    let completion = crate::run_bounded(
        Command::new("python3")
            .args(["-c", &source])
            .arg(path)
            .arg(phase)
            .stdout(log.try_clone()?)
            .stderr(log),
        timeout,
    )?;
    Ok(!completion.timed_out && completion.status.success())
}

fn run_inner(
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
    display_paths: Option<(&Path, &Path)>,
    baseline: Option<&Path>,
    preedit: Option<&Path>,
    worker_network: bool,
) -> io::Result<(
    Completion,
    Lifecycle,
    DisplayEvidence,
    InputEvidence,
    TextEvidence,
)> {
    crate::require_smp_command(cmd)?;
    // Keep Unix socket paths below sockaddr_un's limit, regardless of checkout path.
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("aluminos-qmp-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let socket = dir.join("qmp");
    let listener = UnixListener::bind(&socket)?;
    listener.set_nonblocking(true)?;
    cmd.args(["-S", "-qmp"])
        .arg(format!("unix:{},server=off", socket.display()));
    if std::env::var("ALUMINOS_INPUT_LATENCY").ok().as_deref() == Some("1") {
        cmd.args(["-trace", "enable=virtio_gpu_cmd_res_flush", "-trace", "enable=qmp_enter_input_send_event",
            "-msg", "timestamp=on", "-D"])
            .arg(log_path.with_file_name("input-latency.trace"));
    }
    fs::write(log_path.with_file_name("command.txt"), format!("{cmd:?}\n"))?;
    let mut log = fs::File::create(log_path)?;
    let pinning=std::env::var("ALUMINOS_QEMU_PINNING").ok().map(|spec|parse_pinning(&spec)).transpose()?;
    let input_latency = std::env::var("ALUMINOS_INPUT_LATENCY").ok().as_deref() == Some("1");
    let observe_cpu=cpu_observation(std::env::var("ALUMINOS_QEMU_CPU_OBSERVE").ok().as_deref(),input_latency)?;
    let mut serial_events = crate::serial_events::SerialEvents::new(
        &log_path.with_file_name("serial.log"), &log_path.with_file_name("serial-events.jsonl"))?;
    let mut child = cmd.spawn()?;
    let started = Instant::now();
    let mut stream = None;
    let mut protocol = Protocol {
        display: display_paths.is_some(),
        pin_before_start: pinning.is_some(),
        observe_before_start: observe_cpu,
        ..Protocol::default()
    };
    let mut input_evidence = InputEvidence::default();
    let mut text_evidence = TextEvidence::default();
    let mut input_sent = 0u8;
    let mut worker_released = false;
    let mut worker_request_seen = false;
    let worker_nonce = if worker_network {
        let nonce = fs::read_to_string(log_path.with_file_name("https").join("https-nonce"))?;
        if !crate::network::valid_nonce(&nonce) { return Err(io::Error::other("invalid worker fixture nonce")); }
        Some(nonce)
    } else { None };
    let mut shots = 0u64;
    let mut next_shot = Instant::now();
    let result = (|| {
        loop {
            serial_events.pump()?;
            if stream.is_none() {
                match listener.accept() {
                    Ok((connection, _)) => {
                        connection.set_nonblocking(true)?;
                        stream = Some(connection);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                    Err(e) => return Err(e),
                }
            }
            if let Some(connection) = &mut stream {
                protocol.pump(connection, &mut log)?;
                if matches!(protocol.stage,5|6) && observe_cpu {
                    let reply=protocol.cpu_reply.as_ref().ok_or_else(||io::Error::other("missing owned CPU observation"))?;
                    fs::write(log_path.with_file_name("cpu-observation.json"),serde_json::to_vec_pretty(&json!({
                        "qemu_pid":child.id(),"vcpu_tid":observed_cpu(reply)?,"qmp":reply,
                        "affinity_changed_by_observer":false
                    }))?)?;
                }
                if protocol.stage==6 {
                    protocol.stage=2;
                    Protocol::send(connection,&mut log,&json!({"execute":"cont","id":"start"}))?;
                } else if protocol.stage==5 {
                    let (cpus,io)=pinning.as_ref().expect("requested pinning");
                    let request=log_path.with_file_name("affinity-request.json");
                    fs::write(&request,serde_json::to_vec_pretty(&json!({"cpus":cpus,"io":io,"parent_pid":std::process::id(),"qmp":protocol.cpu_reply.take().expect("QMP CPU reply")}))?)?;
                    let output=Command::new("python3").arg("-c").arg(include_str!("../qemu_affinity.py"))
                        .arg(child.id().to_string()).arg(&request).arg(log_path.with_file_name("affinity.json")).output()?;
                    fs::write(log_path.with_file_name("affinity-check.txt"),&output.stderr)?;
                    if !output.status.success(){return Err(io::Error::other("QEMU affinity verification failed before cont"));}
                    protocol.stage=2;
                    Protocol::send(connection,&mut log,&json!({"execute":"cont","id":"start"}))?;
                }
            }
            if let Some(status) = child.try_wait()? {
                // Events written just before exit remain queued in the socket.
                if let Some(connection) = &mut stream {
                    protocol.pump(connection, &mut log)?;
                }
                if protocol.stage != 3 {
                    return Err(io::Error::other(
                        "QEMU exited before QMP start acknowledgement",
                    ));
                }
                return Ok((
                    Completion {
                        status,
                        timed_out: false,
                    },
                    std::mem::take(&mut protocol.lifecycle),
                    protocol.evidence,
                    input_evidence,
                    text_evidence,
                ));
            }
            if started.elapsed() >= timeout {
                retain_failure_state(log_path, child.id(), &protocol, started, "timeout");
                child.kill()?;
                let status = child.wait()?;
                return Ok((
                    Completion {
                        status,
                        timed_out: true,
                    },
                    std::mem::take(&mut protocol.lifecycle),
                    protocol.evidence,
                    input_evidence,
                    text_evidence,
                ));
            }
            if let (Some((serial_path, screenshot)), Some(connection)) =
                (display_paths, stream.as_mut())
            {
                if protocol.stage == 3
                    && protocol.pending.is_none()
                    && !protocol.evidence.quit_requested
                {
                    if let Some(preedit) = preedit {
                        let baseline = baseline.expect("text baseline");
                        let pinyin = log_path.with_file_name("text-pinyin.ppm");
                        let serial = fs::read_to_string(serial_path)?;
                        let stage = text::progress(&serial).map_err(io::Error::other)?;
                        // Serial may arrive before the ACK for its triggering action,
                        // but never before the host has sent that action.
                        if (stage >= 2 && input_sent < 11)
                            || (stage >= 3 && (input_sent < 30 || !text_evidence.preedit_checked))
                            || (stage >= 4
                                && (input_sent < text::COMMAND_COUNT
                                    || !text_evidence.pinyin_checked))
                        {
                            return Err(io::Error::other("text marker preceded host sequence"));
                        }
                        if let Some(id) = protocol.input_ack.take() {
                            if id.starts_with("text-action-") {
                                text_evidence.input.commands_acknowledged += 1;
                            } else {
                                let (path, phase) = match id.as_str() {
                                    "text-baseline" => (baseline, "baseline"),
                                    "text-preedit" => (preedit, "preedit"),
                                    "text-pinyin" => (pinyin.as_path(), "pinyin"),
                                    "text-final" => (screenshot, "final"),
                                    _ => {
                                        return Err(io::Error::other(
                                            "unexpected text acknowledgement",
                                        ))
                                    }
                                };
                                if !check_text(
                                    path,
                                    phase,
                                    log_path,
                                    timeout.saturating_sub(started.elapsed()),
                                )? {
                                    return Err(io::Error::other(format!(
                                        "text {phase} scanout rejected"
                                    )));
                                }
                                match phase {
                                    "baseline" => text_evidence.input.baseline_checked = true,
                                    "preedit" => text_evidence.preedit_checked = true,
                                    "pinyin" => text_evidence.pinyin_checked = true,
                                    _ => {
                                        text_evidence.input.final_checked = true;
                                        protocol.evidence.screenshot_checked = true;
                                    }
                                }
                            }
                            next_shot = Instant::now() + Duration::from_millis(50);
                        }
                        if protocol.lifecycle.rejected_event
                            || !protocol.lifecycle.shutdowns.is_empty()
                            || started.elapsed() >= timeout
                            || Instant::now() < next_shot
                        {
                            std::thread::sleep(Duration::from_millis(10));
                            continue;
                        }
                        let shot = if !text_evidence.input.baseline_checked && text::ready(&serial)
                        {
                            Some((baseline, "text-baseline"))
                        } else if text_evidence.input.baseline_checked
                            && input_sent == text::PREEDIT_COMMAND_COUNT
                            && !text_evidence.preedit_checked
                        {
                            if stage == 2
                                && serial.ends_with('\n')
                                && text_evidence.input.commands_acknowledged
                                    == text::PREEDIT_COMMAND_COUNT
                            {
                                Some((preedit, "text-preedit"))
                            } else {
                                None
                            }
                        } else if text_evidence.preedit_checked
                            && input_sent == text::PINYIN_COMMAND_COUNT && !text_evidence.pinyin_checked
                        {
                            if stage == 3 && serial.ends_with('\n')
                                && text_evidence.input.commands_acknowledged == text::PINYIN_COMMAND_COUNT
                            { Some((pinyin.as_path(), "text-pinyin")) } else { None }
                        } else if text_evidence.input.baseline_checked
                            && input_sent < text::COMMAND_COUNT
                        {
                            let command = text::command(input_sent).unwrap();
                            protocol.pending = command["id"].as_str().map(str::to_owned);
                            Protocol::send(connection, &mut log, &command)?;
                            input_sent += 1;
                            None
                        } else if stage == 6
                            && serial.ends_with('\n')
                            && text_evidence.input.commands_acknowledged == text::COMMAND_COUNT
                        {
                            if text_evidence.input.final_checked {
                                protocol.evidence.quit_requested = true;
                                protocol.pending = Some("display-quit".into());
                                Protocol::send(
                                    connection,
                                    &mut log,
                                    &json!({"execute":"quit", "id":"display-quit"}),
                                )?;
                                None
                            } else {
                                Some((screenshot, "text-final"))
                            }
                        } else {
                            None
                        };
                        if let Some((path, id)) = shot {
                            match fs::remove_file(path) {
                                Ok(()) => (),
                                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                                Err(e) => return Err(e),
                            }
                            protocol.pending = Some(id.into());
                            Protocol::send(
                                connection,
                                &mut log,
                                &json!({"execute":"screendump", "arguments":{"filename":path}, "id":id}),
                            )?;
                        }
                    } else if let Some(baseline) = baseline {
                        let serial = fs::read_to_string(serial_path)?;
                        let stage = input::progress(&serial).map_err(io::Error::other)?;
                        if stage >= 2 && input_sent < input::COMMAND_COUNT {
                            return Err(io::Error::other("input result preceded host sequence"));
                        }
                        if worker_network && !worker_request_seen {
                            let nonce = worker_nonce.as_ref().expect("worker fixture nonce");
                            let request = fs::read_to_string(log_path.with_file_name("https").join("requests.log"))?;
                            if request == format!("GET /aluminos host=aluminos.test nonce={nonce}\n") {
                                writeln!(log, "{}", json!({"worker-network":"request-pending","nonce":nonce}))?;
                                worker_request_seen = true;
                            } else if !format!("GET /aluminos host=aluminos.test nonce={nonce}\n").starts_with(&request) {
                                return Err(io::Error::other("unexpected worker fixture request before input"));
                            }
                        }
                        if worker_network && worker_request_seen && !worker_released && stage >= 2
                            && input_evidence.commands_acknowledged == input::COMMAND_COUNT {
                            fs::write(log_path.with_file_name("https").join("smp-input-complete"), b"validated guest input result\n")?;
                            writeln!(log, "{}", json!({"worker-network":"input-complete","nonce":worker_nonce.as_ref().unwrap()}))?;
                            worker_released = true;
                        }
                        if let Some(id) = protocol.input_ack.take() {
                            if id.starts_with("input-action-") {
                                input_evidence.commands_acknowledged += 1;
                            } else if id.starts_with("input-baseline-") {
                                input_evidence.baseline_checked = check_input(
                                    baseline,
                                    "baseline",
                                    log_path,
                                    timeout.saturating_sub(started.elapsed()),
                                )?;
                            } else if id.starts_with("input-final-") {
                                input_evidence.final_checked = check_input(
                                    screenshot,
                                    "final",
                                    log_path,
                                    timeout.saturating_sub(started.elapsed()),
                                )?;
                                protocol.evidence.screenshot_checked = input_evidence.final_checked;
                            }
                            // Command acknowledgement precedes every subsequent phase.
                            // Pacing is bounded; only final native markers + pixels prove delivery.
                            next_shot = Instant::now() + Duration::from_millis(50);
                        }
                        if protocol.lifecycle.rejected_event
                            || !protocol.lifecycle.shutdowns.is_empty()
                            || started.elapsed() >= timeout
                            || Instant::now() < next_shot
                        {
                            std::thread::sleep(Duration::from_millis(10));
                            continue;
                        }
                        let command = if !input_evidence.baseline_checked && input::ready(&serial) {
                            shots += 1;
                            Some((baseline, format!("input-baseline-{shots}")))
                        } else if input_evidence.baseline_checked
                            && input_sent < input::COMMAND_COUNT
                            && (!worker_network || worker_request_seen)
                        {
                            let command = input::command(input_sent).unwrap();
                            protocol.pending = command["id"].as_str().map(str::to_owned);
                            Protocol::send(connection, &mut log, &command)?;
                            input_sent += 1;
                            None
                        } else if stage == 4
                            && serial.ends_with('\n')
                            && input_evidence.commands_acknowledged == input::COMMAND_COUNT
                        {
                            if input_evidence.final_checked {
                                protocol.evidence.quit_requested = true;
                                protocol.pending = Some("display-quit".into());
                                Protocol::send(
                                    connection,
                                    &mut log,
                                    &json!({"execute":"quit", "id":"display-quit"}),
                                )?;
                                None
                            } else {
                                shots += 1;
                                Some((screenshot, format!("input-final-{shots}")))
                            }
                        } else {
                            None
                        };
                        if let Some((path, id)) = command {
                            match fs::remove_file(path) {
                                Ok(()) => (),
                                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                                Err(e) => return Err(e),
                            }
                            protocol.pending = Some(id.clone());
                            Protocol::send(
                                connection,
                                &mut log,
                                &json!({"execute":"screendump", "arguments":{"filename":path}, "id":id}),
                            )?;
                        }
                    } else {
                        if protocol.shot_done {
                            protocol.shot_done = false;
                            let check_log =
                                fs::File::create(log_path.with_file_name("display-check.txt"))?;
                            let mut check = Command::new("python3");
                            check
                                .args(["-c", include_str!("../../scripts/test-display.py")])
                                .arg(screenshot)
                                .stdout(check_log.try_clone()?)
                                .stderr(check_log);
                            let completion = crate::run_bounded(
                                &mut check,
                                timeout.saturating_sub(started.elapsed()),
                            )?;
                            protocol.evidence.screenshot_checked =
                                !completion.timed_out && completion.status.success();
                            next_shot = Instant::now() + Duration::from_millis(50);
                        }
                        let serial = fs::read_to_string(serial_path)?;
                        if display::ready(&serial)
                            && !protocol.lifecycle.rejected_event
                            && protocol.lifecycle.shutdowns.is_empty()
                            && started.elapsed() < timeout
                        {
                            if protocol.evidence.screenshot_checked {
                                protocol.evidence.quit_requested = true;
                                protocol.pending = Some("display-quit".into());
                                Protocol::send(
                                    connection,
                                    &mut log,
                                    &json!({"execute":"quit", "id":"display-quit"}),
                                )?;
                            } else if Instant::now() >= next_shot {
                                // Never accept a file left behind by an earlier command/run.
                                match fs::remove_file(screenshot) {
                                    Ok(()) => (),
                                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                                    Err(e) => return Err(e),
                                }
                                shots += 1;
                                let id = format!("display-shot-{shots}");
                                protocol.pending = Some(id.clone());
                                Protocol::send(
                                    connection,
                                    &mut log,
                                    &json!({"execute":"screendump", "arguments":{"filename":screenshot}, "id":id}),
                                )?;
                            }
                        }
                    }
                }
            }
            if let Some(connection) = &stream {
                wait_for_qmp(connection)?;
            } else {
                wait_for_qmp(&listener)?;
            }
        }
    })();
    if let Err(error) = &result {
        retain_failure_state(log_path, child.id(), &protocol, started, &error.to_string());
        let _ = child.kill();
        let _ = child.wait();
    }
    let serial_result = serial_events.finish();
    if result.is_ok() { serial_result?; }
    result
}

fn retain_failure_state(path: &Path, pid: u32, protocol: &Protocol, started: Instant, reason: &str) {
    let mut process = serde_json::Map::new();
    for name in ["status", "stat", "wchan", "schedstat"] {
        process.insert(name.into(), match fs::read_to_string(format!("/proc/{pid}/{name}")) {
            Ok(value) => json!({"text":value}), Err(error) => json!({"unavailable":error.to_string()}),
        });
    }
    let state = json!({"version":1,"pid":pid,"reason":reason,"elapsed_seconds":started.elapsed().as_secs_f64(),
        "qmp_stage":protocol.stage,"pending_command":protocol.pending,"process":process});
    if let Err(error) = fs::write(path.with_file_name("failure-state.json"), state.to_string()) {
        eprintln!("cannot retain QEMU failure state: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    #[test]
    fn event_wait_accepts_pending_connections() {
        let directory = std::env::temp_dir().join(format!("aluminos-wait-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("qmp");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let _client = UnixStream::connect(&path).unwrap();
        wait_for_qmp(&listener).unwrap();
        let _accepted = listener.accept().unwrap();
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn event_wait_handles_idle_response_and_peer_close() {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let started = Instant::now();
        wait_for_qmp(&reader).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(10));
        let mut byte = [0];
        assert_eq!(reader.read(&mut byte).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        writer.write_all(b"reply").unwrap();
        wait_for_qmp(&reader).unwrap();
        let mut reply = [0; 5];
        reader.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"reply");
        drop(writer);
        wait_for_qmp(&reader).unwrap();
        assert_eq!(reader.read(&mut byte).unwrap(), 0);
    }

    struct ResetAfter(std::io::Cursor<Vec<u8>>);
    impl Read for ResetAfter {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            match self.0.read(bytes)? {
                0 => Err(io::Error::from_raw_os_error(104)),
                count => Ok(count),
            }
        }
    }
    impl Write for ResetAfter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn reset_after_display_quit_ack_is_closed_transport_only() {
        let path =
            std::env::temp_dir().join(format!("display-quit-reset-{}.jsonl", std::process::id()));
        let mut log = fs::File::create(&path).unwrap();
        for (ack, partial, display_case, checked) in [
            (true, false, true, true),
            (true, false, true, false),
            (false, false, true, false),
            (true, true, true, false),
            (true, false, false, false),
        ] {
            let mut p = Protocol {
                stage: 3,
                display: display_case,
                pending: Some("display-quit".into()),
                evidence: DisplayEvidence {
                    screenshot_checked: checked,
                    quit_requested: true,
                    quit_acknowledged: false,
                },
                ..Protocol::default()
            };
            let mut transcript = b"{\"event\":\"SHUTDOWN\",\"data\":{\"reason\":\"host-qmp-quit\",\"guest\":false}}\n".to_vec();
            if ack {
                transcript.extend_from_slice(b"{\"return\":{},\"id\":\"display-quit\"}\n");
            }
            if partial {
                transcript.extend_from_slice(b"{\"event\":");
            }
            let mut stream = ResetAfter(std::io::Cursor::new(transcript));
            let result = p.pump(&mut stream, &mut log);
            let expected = ack && !partial && display_case;
            assert_eq!(
                result.is_ok(),
                expected,
                "ack={ack} partial={partial} display={display_case}: {result:?}"
            );
            if expected {
                assert!(
                    p.pump(&mut stream, &mut log).is_ok(),
                    "exit drain also tolerates the closed transport"
                );
                let serial = "AluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n";
                assert_eq!(display::classify_display(
                    Some(0), serial, false, &p.lifecycle, &p.evidence
                ).is_ok(), checked, "transport closure cannot grant visual PASS");
                assert_eq!(p.evidence.screenshot_checked, checked);
                assert!(display::classify_display(
                    Some(1),
                    serial,
                    false,
                    &p.lifecycle,
                    &p.evidence
                )
                .is_err());
                assert!(display::classify_display(
                    Some(0),
                    serial,
                    true,
                    &p.lifecycle,
                    &p.evidence
                )
                .is_err());
            }
        }
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn reset_after_quit_requires_exact_transport_lifecycle() {
        let path=std::env::temp_dir().join(format!("qmp-reset-guards-{}.jsonl",std::process::id()));
        let mut log=fs::File::create(&path).unwrap();
        for invalid in 0..9 {
            let mut p=Protocol { stage:3, display:true,
                evidence:DisplayEvidence {screenshot_checked:false,quit_requested:true,quit_acknowledged:true},
                ..Protocol::default() };
            p.lifecycle.shutdowns.push("host-qmp-quit".into());
            match invalid {
                0=>p.evidence.quit_requested=false,
                1=>p.evidence.quit_acknowledged=false,
                2=>p.pending=Some("other-command".into()),
                3=>p.buffer.extend_from_slice(b"{partial"),
                4=>p.lifecycle.shutdowns.clear(),
                5=>p.lifecycle.shutdowns[0]="guest-shutdown".into(),
                6=>p.lifecycle.rejected_event=true,
                7=>p.lifecycle.shutdowns.push("host-qmp-quit".into()),
                8=>p.stage=2,
                _=>unreachable!(),
            }
            assert!(p.pump(&mut ResetAfter(std::io::Cursor::new(Vec::new())),&mut log).is_err(),"invalid prerequisite {invalid}");
            assert!(!p.evidence.screenshot_checked);
        }
        for reply in [b"{bad-json}\n".as_slice(),b"{\"return\":null,\"id\":\"display-quit\"}\n",b"{\"return\":{},\"id\":\"wrong-quit\"}\n"] {
            let mut p=Protocol{stage:3,display:true,pending:Some("display-quit".into()),..Protocol::default()};
            p.evidence.quit_requested=true;
            p.lifecycle.shutdowns.push("host-qmp-quit".into());
            assert!(p.pump(&mut ResetAfter(std::io::Cursor::new(reply.to_vec())),&mut log).is_err());
            assert!(!p.evidence.quit_acknowledged && !p.evidence.screenshot_checked);
        }
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn reset_after_fixture_quit_tail_is_transport_only() {
        // Deterministic protocol fixture, independent of ignored run output.
        // This checks transport teardown, never benchmark acceptance.
        let tail=include_str!("../tests/fixtures/qmp-quit-tail.txt");
        let marker="{\"host-command\":{\"execute\":\"quit\",\"id\":\"display-quit\"}}\n";
        let mut lines=tail.split_inclusive('\n');
        let command:Value=serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(command["host-command"],json!({"execute":"quit","id":"display-quit"}));
        let inbound=lines.collect::<String>();
        assert_eq!(inbound.lines().count(),2,"exact SHUTDOWN then quit ACK tail");
        let mut p=Protocol {stage:3,display:true,pending:Some("display-quit".into()),..Protocol::default()};
        p.evidence.quit_requested=true;
        let path=std::env::temp_dir().join(format!("qmp-fixture-tail-{}.jsonl",std::process::id()));
        let mut log=fs::File::create(&path).unwrap();
        log.write_all(marker.as_bytes()).unwrap();
        let mut stream=ResetAfter(std::io::Cursor::new(inbound.into_bytes()));
        assert!(p.pump(&mut stream,&mut log).is_ok());
        assert!(p.pump(&mut stream,&mut log).is_ok(),"subsequent exit drain tolerates reset");
        assert!(p.evidence.quit_requested && p.evidence.quit_acknowledged);
        assert!(p.pending.is_none() && p.buffer.is_empty());
        assert_eq!(p.lifecycle.shutdowns,["host-qmp-quit"]);
        assert!(!p.lifecycle.rejected_event && !p.evidence.screenshot_checked);
        let serial="AluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n";
        assert!(display::classify_display(Some(0),serial,false,&p.lifecycle,&p.evidence).is_err());
        drop(log);
        assert_eq!(fs::read(&path).unwrap(),tail.as_bytes(),"fixture tail bytes unchanged by replay");
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn structured_events_and_negotiation() {
        let mut p = Protocol::default();
        assert_eq!(
            p.message(json!({"QMP":{}})).unwrap().unwrap()["execute"],
            "qmp_capabilities"
        );
        assert_eq!(
            p.message(json!({"return":{},"id":"caps"}))
                .unwrap()
                .unwrap()["execute"],
            "cont"
        );
        p.message(json!({"event":"RESUME"})).unwrap();
        p.message(json!({"return":{},"id":"start"})).unwrap();
        p.message(json!({"event":"SHUTDOWN", "data":{"reason":"guest-shutdown","guest":true}}))
            .unwrap();
        assert_eq!(p.lifecycle.shutdowns, ["guest-shutdown"]);
        for event in ["RESET", "GUEST_PANICKED", "GUEST_CRASHLOADED"] {
            p.lifecycle.rejected_event = false;
            p.message(json!({"event":event})).unwrap();
            assert!(p.lifecycle.rejected_event);
        }
        assert!(p.message(json!({"error":{"desc":"failed"}})).is_err());
    }
    #[test]
    fn socket_lifecycle_and_timeout_regressions() {
        let dir = std::env::temp_dir().join(format!("qmp-fixture-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for reason in [
            "guest-shutdown",
            "guest-reset",
            "host-qmp-quit",
            "guest-panic",
        ] {
            let (completion, lifecycle) = run_qmp(
                Command::new("python3").args(["-c", include_str!("../qmp_fixture.py"), reason]),
                Duration::from_secs(3),
                &dir.join("qmp.log"),
            )
            .unwrap();
            assert!(!completion.timed_out);
            let verdict = crate::classify(
                crate::Arch::Aarch64,
                completion.status.code(),
                "AluminOS: TEST PASS",
                false,
                &lifecycle,
            );
            assert_eq!(
                verdict.is_ok(),
                reason == "guest-shutdown",
                "{reason}: {verdict:?}"
            );
        }
        for mode in ["malformed", "truncated"] {
            assert!(run_qmp(
                Command::new("python3").args(["-c", include_str!("../qmp_fixture.py"), mode]),
                Duration::from_secs(3),
                &dir.join("qmp.log")
            )
            .is_err());
        }
        let mut bystander = Command::new("sleep").arg("10").spawn().unwrap();
        let start = Instant::now();
        let result = run_qmp(
            Command::new("python3").args(["-c", include_str!("../qmp_fixture.py"), "silent"]),
            Duration::from_millis(100),
            &dir.join("qmp.log"),
        );
        let unaffected = bystander.try_wait().unwrap().is_none();
        bystander.kill().unwrap();
        bystander.wait().unwrap();
        assert!(result.unwrap().0.timed_out);
        let diagnostic: Value = serde_json::from_slice(&fs::read(dir.join("failure-state.json")).unwrap()).unwrap();
        assert_eq!(diagnostic["reason"], "timeout");
        assert!(diagnostic["pid"].as_u64().unwrap() > 0);
        assert!(diagnostic["process"]["status"]["text"].as_str().unwrap().contains("Pid:"));
        assert!(unaffected);
        assert!(start.elapsed() < Duration::from_secs(3));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "requires QEMU installed on approved Spark runner"]
    fn real_qemu_negotiates_and_remains_bounded() {
        let dir = std::env::temp_dir().join(format!("qmp-smoke-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (completion, _) = run_qmp(
            Command::new("qemu-system-x86_64").args([
                "-machine",
                "none",
                "-display",
                "none",
                "-nodefaults",
            ]),
            Duration::from_millis(300),
            &dir.join("qmp.log"),
        )
        .unwrap();
        assert!(completion.timed_out);
        let log = fs::read_to_string(dir.join("qmp.log")).unwrap();
        assert!(log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|value| value["id"] == "start" && value.get("return").is_some()));
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod pinning_tests {
    use super::*;
    fn negotiated(p:&mut Protocol)->Value {
        assert_eq!(p.message(json!({"QMP":{}})).unwrap().unwrap(),json!({"execute":"qmp_capabilities","id":"caps"}));
        p.message(json!({"id":"caps","return":{}})).unwrap().unwrap()
    }
    #[test]
    fn default_startup_has_no_cpu_observation_command(){
        let mut p=Protocol::default();
        assert_eq!(negotiated(&mut p),json!({"execute":"cont","id":"start"}));
        assert_eq!(p.stage,2);assert!(p.cpu_reply.is_none());
        assert!(p.message(json!({"id":"start","return":{}})).unwrap().is_none());
        assert_eq!(p.stage,3);
    }
    #[test]
    fn observer_only_retains_real_identity_before_normal_startup(){
        let mut p=Protocol{observe_before_start:true,..Protocol::default()};
        assert_eq!(negotiated(&mut p),json!({"execute":"query-cpus-fast","id":"observe-cpus"}));
        assert!(p.message(json!({"id":"start","return":{}})).is_err());
        let reply=json!({"id":"observe-cpus","return":[{"cpu-index":0,"thread-id":123,"qom-path":"/machine/cpu0"}]});
        assert!(p.message(reply.clone()).unwrap().is_none());
        assert_eq!(p.cpu_reply,Some(reply.clone()));assert_eq!(observed_cpu(&reply).unwrap(),123);
        assert_eq!(p.stage,6);assert!(!p.pin_before_start); // no affinity handshake
        assert!(p.message(reply).is_err()); // duplicate is never a second identity
        p.stage=2; // owner persists raw observation before sending normal cont
        assert!(p.message(json!({"id":"start","return":{}})).unwrap().is_none());
        assert_eq!(p.stage,3);
    }
    #[test]
    fn observer_rejects_missing_duplicate_malformed_or_nonpositive_identity(){
        for cpus in [json!(null),json!([]),json!([{}]),json!([{"cpu-index":1,"thread-id":123}]),
            json!([{"cpu-index":0}]),json!([{"cpu-index":0,"thread-id":0}]),
            json!([{"cpu-index":0,"thread-id":-1}]),json!([{"cpu-index":0,"thread-id":"123"}]),
            json!([{"cpu-index":0,"thread-id":2147483648u64}]),
            json!([{"cpu-index":0,"thread-id":123},{"cpu-index":0,"thread-id":124}])]
        {
            let mut p=Protocol{observe_before_start:true,..Protocol::default()};negotiated(&mut p);
            assert!(p.message(json!({"id":"observe-cpus","return":cpus})).is_err());
            assert_eq!(p.stage,4);assert!(p.cpu_reply.is_none());
        }
    }
    #[test]
    fn observer_selection_is_explicit_and_needs_input_fixture(){
        for fixture in [false,true] {for selector in [None,Some("0")] {assert!(!cpu_observation(selector,fixture).unwrap());}}
        assert!(cpu_observation(Some("1"),true).unwrap());
        assert!(cpu_observation(Some("1"),false).is_err());
        for bad in ["", "true", "01", "2"] {assert!(cpu_observation(Some(bad),true).is_err());}
    }
    #[test]
    fn observer_with_existing_affinity_still_waits_for_affinity_owner(){
        let mut p=Protocol{pin_before_start:true,observe_before_start:true,..Protocol::default()};
        assert_eq!(negotiated(&mut p),json!({"execute":"query-cpus-fast","id":"pin-cpus"}));
        assert!(p.message(json!({"id":"pin-cpus","return":[{"cpu-index":0,"thread-id":123}]})).unwrap().is_none());
        assert_eq!(p.stage,5);assert!(p.message(json!({"id":"start","return":{}})).is_err());
    }
    #[test]
    fn resume_waits_for_real_cpu_reply_and_affinity_application(){
        let mut p=Protocol{pin_before_start:true,..Protocol::default()};
        assert_eq!(p.message(json!({"QMP":{}})).unwrap().unwrap()["execute"],"qmp_capabilities");
        assert_eq!(p.message(json!({"id":"caps","return":{}})).unwrap().unwrap()["execute"],"query-cpus-fast");
        assert_eq!(p.stage,4);
        assert!(p.message(json!({"id":"pin-cpus","return":[{"cpu-index":0,"thread-id":123}]})).unwrap().is_none());
        assert_eq!(p.stage,5);assert!(p.cpu_reply.is_some());
        assert!(p.message(json!({"id":"start","return":{}})).is_err());
        // Only successful owned-child affinity application may set stage2.
        p.stage=2;
        assert!(p.message(json!({"id":"start","return":{}})).unwrap().is_none());
        assert_eq!(p.stage,3);
    }
    #[test]
    fn placement_rejects_overlap_duplicate_and_unsupported_counts(){
        assert_eq!(parse_pinning("5,6,7,8:9").unwrap(),(vec![5,6,7,8],9));
        assert_eq!(parse_pinning("5:9").unwrap(),(vec![5],9));
        for bad in ["", "5", "5:5", "5,5,7,8:9", "5,6:9", "-1:9", "5:abc", "5,6,7,8:8"]{
            assert!(parse_pinning(bad).is_err(),"{bad}");
        }
    }
}
