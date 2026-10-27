//! Synchronous nonblocking QMP pump. QEMU starts stopped so no guest event can
//! precede capability negotiation; the same loop owns events and the deadline.
use crate::{
    browser::{self, Action as BrowserAction},
    display::{self, DisplayEvidence},
    input::{self, InputEvidence},
    text::{self, TextEvidence},
    Arch, Completion, Lifecycle,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::net::UnixListener,
    path::Path,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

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
            let id = self.pending.take().unwrap();
            if id == "display-quit" {
                self.evidence.quit_acknowledged = true;
            } else if id.starts_with("input-") || id.starts_with("text-") || id.starts_with("browser-") {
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
                self.stage = 2;
                Ok(Some(json!({"execute":"cont", "id":"start"})))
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
                // This ends transport only; run_inner still waits/reaps and the
                // display classifier still checks exit, deadline and lifecycle.
                Err(e)
                    if e.kind() == io::ErrorKind::ConnectionReset
                        && self.display
                        && self.evidence.screenshot_checked
                        && self.evidence.quit_requested
                        && self.evidence.quit_acknowledged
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

/// x86-only native input acceptance, sharing the display/lifecycle QMP pump.
/// Baseline and final must be distinct artifact paths.
pub fn run_input_qmp(
    arch: Arch,
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
    serial: &Path,
    baseline: &Path,
    screenshot: &Path,
) -> io::Result<(Completion, Lifecycle, DisplayEvidence, InputEvidence)> {
    if arch != Arch::X86_64 || baseline == screenshot {
        return Err(io::Error::other(
            "input requires x86 and distinct baseline/final paths",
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

/// Actual native browser scenario, using the same sole QMP reader and teardown.
pub fn run_browser_qmp(arch:Arch, cmd:&mut Command, timeout:Duration,
    log_path:&Path, serial:&Path, baseline:&Path, preedit:&Path, screenshot:&Path)
    ->io::Result<(Completion,Lifecycle,DisplayEvidence,TextEvidence)> {
    if arch!=Arch::X86_64 || baseline==preedit || baseline==screenshot || preedit==screenshot {
        return Err(io::Error::other("browser requires x86 and distinct capture paths"));
    }
    run_inner(cmd,timeout,log_path,Some((serial,screenshot)),Some(baseline),Some(preedit),true)
        .map(|(c,l,d,_,t)|(c,l,d,t))
}
fn check_browser(path:&Path, phase:&str, log_path:&Path, timeout:Duration)->io::Result<bool> {
    let log=fs::File::create(log_path.with_file_name(format!("browser-{phase}-check.txt")))?;
    let source=format!("ns={{'__name__':'ppm_parser'}}\nexec({},ns)\nparse=ns['parse']\npixel=ns['pixel']\n{}",
        serde_json::to_string(include_str!("../../scripts/test-display.py"))?,
        include_str!("../../scripts/test-browser.py"));
    let completion=crate::run_bounded(Command::new("python3").args(["-c",&source])
        .arg(path).arg(phase).stdout(log.try_clone()?).stderr(log),timeout)?;
    Ok(!completion.timed_out && completion.status.success())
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
    browser_mode: bool,
) -> io::Result<(
    Completion,
    Lifecycle,
    DisplayEvidence,
    InputEvidence,
    TextEvidence,
)> {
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
    fs::write(log_path.with_file_name("command.txt"), format!("{cmd:?}\n"))?;
    let mut log = fs::File::create(log_path)?;
    let mut child = cmd.spawn()?;
    let started = Instant::now();
    let mut stream = None;
    let mut protocol = Protocol {
        display: display_paths.is_some(),
        ..Protocol::default()
    };
    let mut input_evidence = InputEvidence::default();
    let mut text_evidence = TextEvidence::default();
    let mut browser_sequence=browser::Sequence::default();
    let mut input_sent = 0u8;
    let mut shots = 0u64;
    let mut next_shot = Instant::now();
    let result = (|| {
        loop {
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
                    if browser_mode {
                        let baseline=baseline.expect("browser baseline");
                        let preedit=preedit.expect("browser preedit");
                        let serial=fs::read_to_string(serial_path)?;
                        let ready=browser::ready(&serial).map_err(io::Error::other)?;
                        if let Some(id)=protocol.input_ack.take() {
                            let checked=match id.as_str() {
                                "browser-baseline"=>check_browser(baseline,"baseline",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-pinyin"=>check_browser(&log_path.with_file_name("browser-pinyin.ppm"),"pinyin",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-preedit"=>check_browser(preedit,"preedit",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-source-focus"=>check_browser(&log_path.with_file_name("browser-source-focus.ppm"),"source-focus",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-focus"=>check_browser(&log_path.with_file_name("browser-focus.ppm"),"focus",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-resized"=>check_browser(&log_path.with_file_name("browser-resized.ppm"),"resized",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-edited"=>check_browser(&log_path.with_file_name("browser-edited.ppm"),"edited",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-chrome"=>check_browser(&log_path.with_file_name("browser-chrome.ppm"),"chrome",log_path,timeout.saturating_sub(started.elapsed()))?,
                                "browser-final"=>check_browser(screenshot,"final",log_path,timeout.saturating_sub(started.elapsed()))?,
                                _=>false,
                            };
                            browser_sequence.acknowledge(&id,checked).map_err(io::Error::other)?;
                            text_evidence=browser_sequence.evidence;
                            protocol.evidence.screenshot_checked=text_evidence.input.final_checked;
                            // Ordered ACKs remain mandatory; semantic capture barriers govern
                            // delivery progress. Do not idle 250 ms after every physical edge.
                            next_shot=Instant::now()+Duration::from_millis(if id.starts_with("browser-action-"){50}else{250});
                        }
                        if ready && !protocol.lifecycle.rejected_event && protocol.lifecycle.shutdowns.is_empty()
                            && browser::advance(&serial,browser_sequence.evidence.input.commands_acknowledged)
                            && (!browser_sequence.evidence.input.final_checked || browser::navigated(&serial))
                            && started.elapsed()<timeout && Instant::now()>=next_shot {
                            let action=browser_sequence.next().map_err(io::Error::other)?;
                            let command=match action {
                                BrowserAction::Input(index)=>browser::command(index).expect("bounded browser action"),
                                BrowserAction::Capture(phase)=>{
                                    let focus=log_path.with_file_name("browser-focus.ppm");
                                    let source_focus=log_path.with_file_name("browser-source-focus.ppm");
                                    let resized=log_path.with_file_name("browser-resized.ppm");
                                    let pinyin=log_path.with_file_name("browser-pinyin.ppm");
                                    let edited=log_path.with_file_name("browser-edited.ppm");
                                    let chrome=log_path.with_file_name("browser-chrome.ppm");
                                    let path=match phase {"edited"=>edited.as_path(),"chrome"=>chrome.as_path(),"baseline"=>baseline,"preedit"=>preedit,"focus"=>focus.as_path(),"source-focus"=>source_focus.as_path(),"resized"=>resized.as_path(),"pinyin"=>pinyin.as_path(),_=>screenshot};
                                    match fs::remove_file(path) {Ok(())=>(),Err(e) if e.kind()==io::ErrorKind::NotFound=>(),Err(e)=>return Err(e)}
                                    json!({"execute":"screendump","arguments":{"filename":path},"id":action.id()})
                                },
                                BrowserAction::Quit=>{
                                    protocol.evidence.quit_requested=true;
                                    json!({"execute":"quit","id":action.id()})
                                },
                            };
                            protocol.pending=Some(action.id());
                            Protocol::send(connection,&mut log,&command)?;
                        }
                    } else if let Some(preedit) = preedit {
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
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_after_display_quit_ack_is_closed_transport_only() {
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
        let path =
            std::env::temp_dir().join(format!("display-quit-reset-{}.jsonl", std::process::id()));
        let mut log = fs::File::create(&path).unwrap();
        for (ack, partial, display_case) in [
            (true, false, true),
            (false, false, true),
            (true, true, true),
            (true, false, false),
        ] {
            let mut p = Protocol {
                stage: 3,
                display: display_case,
                pending: Some("display-quit".into()),
                evidence: DisplayEvidence {
                    screenshot_checked: true,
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
                assert!(display::classify_display(
                    Some(0),
                    serial,
                    false,
                    &p.lifecycle,
                    &p.evidence
                )
                .is_ok());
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
