pub mod smp;
pub mod host_clock;
pub mod network;
pub mod launch;
pub mod display;
pub mod block;
pub mod x86_wall_clock;
pub mod clock_evidence;
pub mod memory_probe;
pub mod owner_ledger;
pub mod qmp;
pub mod timing;
pub mod vm_inputs;
pub mod serial_events;
pub mod input;
pub mod text;
#[derive(Debug, Default)]
pub struct Lifecycle {
    pub shutdowns: Vec<String>,
    pub rejected_event: bool,
}

use std::{
    io,
    process::{Command, ExitStatus},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    Aarch64,
    X86_64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
}
impl Arch {
    pub fn name(self) -> &'static str {
        match self {
            Self::Aarch64 => "aarch64",
            Self::X86_64 => "x86_64",
        }
    }
    pub fn triple(self) -> String {
        format!("{}-unknown-none", self.name())
    }
}
pub fn classify(
    arch: Arch,
    code: Option<i32>,
    serial: &str,
    timed_out: bool,
    lifecycle: &Lifecycle,
) -> Result<Verdict, String> {
    if timed_out {
        return Err("QEMU timed out".into());
    }
    let pass = serial
        .lines()
        .filter(|l| *l == "AluminOS: TEST PASS")
        .count();
    let fail = serial
        .lines()
        .filter(|l| *l == "AluminOS: TEST FAIL")
        .count();
    let result = match (pass, fail) {
        (1, 0) => Verdict::Pass,
        (0, 1) => Verdict::Fail,
        _ => return Err("missing or conflicting serial result markers".into()),
    };
    let expected = match (arch, result) {
        (Arch::X86_64, Verdict::Pass) => 33,
        (Arch::X86_64, Verdict::Fail) => 35,
        (Arch::Aarch64, _) => 0,
    };
    if code != Some(expected) {
        return Err(format!(
            "serial {result:?}, but exit {code:?}; expected {expected}"
        ));
    }
    if arch == Arch::Aarch64
        && (lifecycle.rejected_event || lifecycle.shutdowns != ["guest-shutdown"])
    {
        return Err(format!(
            "ARM requires one QMP guest-shutdown without reset/crash: {lifecycle:?}"
        ));
    }
    Ok(result)
}
pub struct Completion {
    pub status: ExitStatus,
    pub timed_out: bool,
}
/// Every AluminOS QEMU launch must expose multiple CPUs. Old diagnostic
/// profiles cannot silently become acceptance paths for single-CPU code.
pub fn require_smp_launch(args: &[String]) -> Result<(), &'static str> {
    let mut counts=args.windows(2).filter(|pair|pair[0]=="-smp");
    let value=counts.next().ok_or("QEMU requires explicit SMP topology")?;
    if counts.next().is_some() || value[1].parse::<usize>().ok().is_none_or(|n|n<2) {
        return Err("single-CPU QEMU launch removed; use a qualified SMP profile");
    }
    Ok(())
}
pub fn require_smp_command(cmd: &Command) -> io::Result<()> {
    if cmd.get_program().to_string_lossy().contains("qemu-system-") {
        let args=cmd.get_args().map(|s|s.to_string_lossy().into_owned()).collect::<Vec<_>>();
        require_smp_launch(&args).map_err(|e|io::Error::new(io::ErrorKind::InvalidInput,e))?;
    }
    Ok(())
}
pub fn run_bounded(cmd: &mut Command, timeout: Duration) -> io::Result<Completion> {
    require_smp_command(cmd)?;
    let mut child = cmd.spawn()?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(Completion {
                    status,
                    timed_out: false,
                });
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            Ok(None) => (),
        }
        if started.elapsed() >= timeout {
            // kill() addresses this Child only, never a name, process group or other runner.
            if let Err(e) = child.kill() {
                if child.try_wait()?.is_none() {
                    let _ = child.wait();
                    return Err(e);
                }
            }
            return Ok(Completion {
                status: child.wait()?,
                timed_out: true,
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn guest_shutdown() -> Lifecycle {
        Lifecycle {
            shutdowns: vec!["guest-shutdown".into()],
            rejected_event: false,
        }
    }
    #[test]
    fn arm_requires_unambiguous_guest_shutdown_after_result() {
        for marker in ["AluminOS: TEST PASS", "AluminOS: TEST FAIL"] {
            for reason in [
                "guest-reset",
                "host-qmp-quit",
                "host-signal",
                "guest-panic",
                "unknown",
            ] {
                let lifecycle = Lifecycle {
                    shutdowns: vec![reason.into()],
                    rejected_event: false,
                };
                assert!(
                    classify(Arch::Aarch64, Some(0), marker, false, &lifecycle).is_err(),
                    "accepted {reason}"
                );
            }
            assert!(
                classify(Arch::Aarch64, Some(0), marker, false, &Lifecycle::default()).is_err()
            );
            let mut lifecycle = guest_shutdown();
            lifecycle.rejected_event = true;
            assert!(classify(Arch::Aarch64, Some(0), marker, false, &lifecycle).is_err());
            lifecycle.rejected_event = false;
            lifecycle.shutdowns.push("guest-shutdown".into());
            assert!(classify(Arch::Aarch64, Some(0), marker, false, &lifecycle).is_err());
        }
    }
    #[test]
    fn serial_and_board_exit_must_agree() {
        for (arch, pass, fail) in [(Arch::X86_64, 33, 35), (Arch::Aarch64, 0, 0)] {
            assert_eq!(
                classify(
                    arch,
                    Some(pass),
                    "AluminOS: TEST PASS\r\n",
                    false,
                    &guest_shutdown()
                ),
                Ok(Verdict::Pass)
            );
            assert_eq!(
                classify(
                    arch,
                    Some(fail),
                    "AluminOS: TEST FAIL\n",
                    false,
                    &guest_shutdown()
                ),
                Ok(Verdict::Fail)
            );
            for serial in [
                "",
                "prefix AluminOS: TEST PASS",
                "AluminOS: TEST PASS\nAluminOS: TEST FAIL",
                "AluminOS: TEST PASS extra",
                "AluminOS: TEST PASS\nAluminOS: TEST PASS",
                "AluminOS: TEST FAIL\nAluminOS: TEST FAIL",
            ] {
                assert!(classify(arch, Some(pass), serial, false, &guest_shutdown()).is_err());
            }
            assert!(
                classify(
                    arch,
                    Some(1),
                    "AluminOS: TEST PASS",
                    false,
                    &guest_shutdown()
                )
                .is_err()
            );
            assert!(classify(arch, None, "AluminOS: TEST PASS", false, &guest_shutdown()).is_err());
            assert!(
                classify(
                    arch,
                    Some(pass),
                    "AluminOS: TEST PASS",
                    true,
                    &guest_shutdown()
                )
                .is_err()
            );
        }
        assert!(
            classify(
                Arch::X86_64,
                Some(35),
                "AluminOS: TEST PASS",
                false,
                &guest_shutdown()
            )
            .is_err()
        );
        assert!(
            classify(
                Arch::X86_64,
                Some(33),
                "AluminOS: TEST FAIL",
                false,
                &guest_shutdown()
            )
            .is_err()
        );
    }
    #[test]
    fn timeout_reaps_only_its_own_child() {
        let mut bystander = Command::new("sleep").arg("10").spawn().unwrap();
        let started = std::time::Instant::now();
        let result = run_bounded(Command::new("sleep").arg("10"), Duration::from_millis(60));
        let unaffected = bystander.try_wait().unwrap().is_none();
        bystander.kill().unwrap();
        bystander.wait().unwrap();
        let result = result.unwrap();
        assert!(result.timed_out);
        assert!(!result.status.success());
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(unaffected);
    }
    #[test]
    fn normal_completion_is_not_timeout() {
        let result = run_bounded(
            Command::new("sh").args(["-c", "exit 7"]),
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(!result.timed_out);
        assert_eq!(result.status.code(), Some(7));
    }
}

#[path="../../kernel/src/application.rs"]
pub mod application;
