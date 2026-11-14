pub mod smp;
pub mod host_clock;
pub mod browser;
pub mod desktop_media;
pub mod video;
pub mod network;
pub mod launch;
pub mod display;
pub mod block;
pub mod x86_inputs;
pub mod x86_wall_clock;
pub mod clock_evidence;
pub mod memory_probe;
pub mod mapping_benchmark;
pub mod memory_compare;
pub mod owner_ledger;
pub use memory_probe::{classify_memory_probe, ImageCase, MemoryCase};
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
    path::Path,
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
pub fn qemu_args(arch: Arch, fat: &Path, code: &Path, vars: &Path) -> Vec<String> {
    let board: &[&str] = match arch {
        Arch::Aarch64 => &[
            "-machine",
            "virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off",
            "-accel",
            "kvm",
            "-cpu",
            "host",
        ],
        Arch::X86_64 => &[
            "-machine",
            "pc-q35-8.2,acpi=on",
            "-accel",
            "tcg",
            "-cpu",
            "Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce",
            "-device",
            "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ],
    };
    let mut args: Vec<String> = board.iter().map(|s| s.to_string()).collect();
    args.extend(
        [
            "-m",
            "512M",
            "-smp",
            "4",
            "-display",
            "none",
            "-serial",
            "stdio",
            "-monitor",
            "none",
            "-nic",
            "none",
            "-boot",
            "menu=on,splash-time=0",
            "-no-reboot",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    args.extend([
        "-drive".into(),
        format!("if=pflash,format=raw,readonly=on,file={}", code.display()),
        "-drive".into(),
        format!("if=pflash,format=raw,file={}", vars.display()),
        "-drive".into(),
        format!(
            "{}format=raw,readonly=on,file=fat:ro:{}",
            if arch == Arch::X86_64 {
                "if=none,id=esp,"
            } else {
                ""
            },
            fat.display()
        ),
    ]);
    if arch == Arch::X86_64 {
        args.extend(["-device".into(), "virtio-blk-pci,drive=esp".into()]);
    }
    args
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
    #[test]
    fn qemu_commands_use_correct_boards_firmware_and_acceleration() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            let args = qemu_args(
                arch,
                Path::new("/fat"),
                Path::new("/code"),
                Path::new("/vars"),
            );
            let pair =
                |flag: &str, value: &str| args.windows(2).any(|p| p[0] == flag && p[1] == value);
            assert!(pair(
                "-drive",
                "if=pflash,format=raw,readonly=on,file=/code"
            ));
            assert!(pair("-drive", "if=pflash,format=raw,file=/vars"));
            if arch == Arch::X86_64 {
                assert!(pair(
                    "-drive",
                    "if=none,id=esp,format=raw,readonly=on,file=fat:ro:/fat"
                ));
                assert!(pair("-device", "virtio-blk-pci,drive=esp"));
            } else {
                assert!(pair("-drive", "format=raw,readonly=on,file=fat:ro:/fat"));
            }
            assert!(pair("-serial", "stdio"));
            assert!(pair("-nic", "none"));
            assert!(pair("-boot", "menu=on,splash-time=0"));
            assert!(
                !args
                    .iter()
                    .any(|s| s == "-no-shutdown" || s == "-dtb" || s == "-kernel")
            );
            match arch {
                Arch::Aarch64 => {
                    assert!(pair(
                        "-machine",
                        "virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off"
                    ));
                    assert!(pair("-accel", "kvm"));
                    assert!(pair("-cpu", "host"));
                }
                Arch::X86_64 => {
                    assert!(pair("-machine", "pc-q35-8.2,acpi=on"));
                    assert!(pair("-accel", "tcg"));
                    assert!(pair("-cpu", "Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce"));
                    assert!(pair("-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"));
                }
            }
        }
    }
}

/// The desktop image has graphics and modern PCI input devices on both boards.
pub fn qemu_args_for_case(
    arch: Arch,
    fat: &Path,
    code: &Path,
    vars: &Path,
    case: ImageCase,
) -> Vec<String> {
    let mut args = qemu_args(arch, fat, code, vars);
    if case.uses_smp_qemu() {
        if arch == Arch::X86_64 {
            let accel=args.iter().position(|arg|arg=="-accel").unwrap();
            args[accel+1]="tcg,thread=single".into();
            let cpu=args.iter().position(|arg|arg=="-cpu").unwrap();
            args[cpu+1]=launch::X86_SMP_CPU.into();
        }
        let cpus = args.iter().position(|a| a == "-smp").unwrap();
        args[cpus + 1] = if arch==Arch::X86_64 {"4".into()} else if matches!(case, ImageCase::SmpTopology | ImageCase::SmpRuntime | ImageCase::SmpDeadlines) {launch::topology_cpus().expect("validated topology profile").to_string()} else {"4".into()};
    }
    // Public browsing needs the same 8GiB budget as the ARM diagnostic workloads.
    // Keep small non-browser runtime gates on their original launch contracts.
    if (case.uses_large_browser_profile() && (arch == Arch::Aarch64 || matches!(case,ImageCase::BrowserExt4|ImageCase::BrowserGoogle|ImageCase::BrowserGpu|ImageCase::BrowserAudio|ImageCase::BrowserVideo|ImageCase::BrowserDesktopMedia)))
        || (arch == Arch::X86_64 && case == ImageCase::BrowserSmp) {
        let memory = args.iter().position(|a| a == "-m").unwrap();
        args[memory + 1] = "8192M".into();
    }
    if case==ImageCase::BrowserAudio {
        let memory=args.iter().position(|a|a=="-m").unwrap();args[memory+1]=launch::audio_browser_memory().expect("audio memory").into();
    }
    // The complete current Web engine includes large native stage-thread stacks.
    if arch == Arch::X86_64 && matches!(case,ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4) {
        let memory = args.iter().position(|a| a == "-m").unwrap();
        args[memory + 1] = "1024M".into();
    }
    if case.uses_display() {
        if case.uses_gpu() {
            args.extend(["-device", launch::GPU_DEVICE].map(str::to_owned));
            if arch == Arch::X86_64 { args.extend(["-vga", "none"].map(str::to_owned)); }
        } else {
        let graphics = match arch {
            Arch::Aarch64 => ["-device", "ramfb"],
            Arch::X86_64 => ["-vga", "std"],
        };
        args.extend(graphics.map(str::to_owned));
        }
        args.extend(["-device", "virtio-keyboard-pci,disable-legacy=on,disable-modern=off",
            "-device", "virtio-tablet-pci,disable-legacy=on,disable-modern=off"].map(str::to_owned));
    }
    if case==ImageCase::Audio || case.uses_browser_audio() {
        args.extend(["-audiodev".into(),format!("wav,id=audio0,path={}",fat.parent().unwrap().join("audio.wav").display()),
            "-device".into(),"virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off".into()]);
    }
    if case.is_block() {
        args.extend(["-drive".into(),block::drive(&fat.parent().unwrap().join("block-test.raw"),case.block_read_only()),"-device".into(),block::DEVICE.into()]);
    }
    if case.uses_network() {
        if arch == Arch::X86_64 {
            let cpu = args.iter().position(|a| a == "-cpu").unwrap();
            args[cpu + 1] = if case.uses_smp_qemu(){network::SMP_CPU}else{network::CPU}.into();
        }
        args.extend(["-netdev", "user,id=net0", "-device", network::DEVICE].map(str::to_owned));
    }
    args
}
pub mod boot_disk;

#[path="../../kernel/src/application.rs"]
pub mod application;
