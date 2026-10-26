//! Synchronous nonblocking QMP pump. QEMU starts stopped so no guest event can
//! precede capability negotiation; the same loop owns events and the deadline.
use crate::{
    display::{self, DisplayEvidence},
    Completion, Lifecycle,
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
    run_inner(cmd, timeout, log_path, None)
        .map(|(completion, lifecycle, _)| (completion, lifecycle))
}

pub fn run_display_qmp(
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
    serial: &Path,
    screenshot: &Path,
) -> io::Result<(Completion, Lifecycle, DisplayEvidence)> {
    run_inner(cmd, timeout, log_path, Some((serial, screenshot)))
}

fn run_inner(
    cmd: &mut Command,
    timeout: Duration,
    log_path: &Path,
    display_paths: Option<(&Path, &Path)>,
) -> io::Result<(Completion, Lifecycle, DisplayEvidence)> {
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
                ));
            }
            if let (Some((serial_path, screenshot)), Some(connection)) =
                (display_paths, stream.as_mut())
            {
                if protocol.stage == 3
                    && protocol.pending.is_none()
                    && !protocol.evidence.quit_requested
                {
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
