use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use xtask::{classify, classify_memory_probe, qemu_args_for_case, Arch, ImageCase};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const TOOLCHAIN: &str = "nightly-2026-10-26";
fn pin(key: &str) -> &'static str {
    include_str!("../dependencies.txt")
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .expect("missing dependency pin")
}
fn checked(cmd: &mut Command) -> Result<()> {
    eprintln!("+ {cmd:?}");
    let status = cmd.status()?;
    if !status.success() {
        return Err(format!("command failed ({status}): {cmd:?}").into());
    }
    Ok(())
}
fn verify(path: &Path, expected: &str) -> Result<String> {
    let out = Command::new("sha256sum").arg(path).output()?;
    let text = String::from_utf8(out.stdout)?;
    if !out.status.success() || text.split_whitespace().next() != Some(expected) {
        return Err(format!(
            "SHA256 mismatch: {} (expected {expected}, got {text})",
            path.display()
        )
        .into());
    }
    Ok(text)
}
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}
fn enforce_runner() -> Result<()> {
    let hostname = String::from_utf8(Command::new("hostname").output()?.stdout)?;
    let host = hostname.trim();
    if !["spark-a862", "spark-acb5"].contains(&host) {
        return Err(
            format!("unsupported runner {host}; build/test require spark-2 or spark-3").into(),
        );
    }
    Ok(())
}

fn limine(root: &Path, arch: Arch) -> Result<PathBuf> {
    let cache = root.join("target/xtask/deps/limine-12.9.4");
    fs::create_dir_all(&cache)?;
    let archive = cache.join("limine-binary.tar.xz");
    if !archive.exists() {
        let part = cache.join(format!("download-{}.part", std::process::id()));
        checked(
            Command::new("curl")
                .args([
                    "--fail",
                    "--location",
                    "--silent",
                    "--show-error",
                    "--max-time",
                    "120",
                    "--output",
                ])
                .arg(&part)
                .arg(pin("limine_url")),
        )?;
        verify(&part, pin("limine_sha256"))?;
        fs::rename(part, &archive)?;
    }
    verify(&archive, pin("limine_sha256"))?;
    checked(
        Command::new("tar")
            .arg("xf")
            .arg(&archive)
            .arg("-C")
            .arg(&cache),
    )?;
    let name = match arch {
        Arch::Aarch64 => "BOOTAA64.EFI",
        Arch::X86_64 => "BOOTX64.EFI",
    };
    let efi = cache.join("limine-binary").join(name);
    verify(&efi, pin(name))?;
    Ok(efi)
}
fn build(root: &Path, invocation: &Path, arch: Arch, case: ImageCase) -> Result<PathBuf> {
    let variant = case.id();
    let output = invocation.join("build").join(arch.name()).join(variant);
    let fat = output.join("fat");
    fs::create_dir_all(fat.join("EFI/BOOT"))?;
    let efi = limine(root, arch)?;
    let mut cmd = Command::new("rustup");
    cmd.args(["run", TOOLCHAIN, "cargo"]);
    cmd.current_dir(root)
        .args([
            "rustc",
            "-Zbuild-std=core,alloc",
            "-Zbuild-std-features=",
            "--locked",
            "-p",
            "aluminos-kernel",
            "--bin",
            "aluminos-kernel",
            "--release",
            "--target",
        ])
        .arg(arch.triple());
    // Separate build trees prevent feature-unification or stale artifact confusion.
    cmd.arg("--target-dir").arg(output.join("cargo"));
    if let Some(feature) = case.feature() {
        cmd.args(["--features", feature]);
    }
    // kernel/build.rs owns architecture linker scripts and linker settings.
    fs::write(
        output.join("build-command.txt"),
        format!("case={case:?}\n{cmd:?}\n"),
    )?;
    checked(&mut cmd)?;
    checked(
        Command::new("python3")
            .arg("-c")
            .arg(include_str!("../snapshot.py"))
            .arg("--verify")
            .arg(root)
            .arg(invocation.join("source-manifest.json")),
    )?;
    let kernel = output
        .join("cargo")
        .join(arch.triple())
        .join("release/aluminos-kernel");
    checked(
        Command::new("python3")
            .arg(root.join("scripts/test-kernel-layout.py"))
            .arg(&kernel),
    )?;
    fs::copy(&kernel, fat.join("kernel"))?;
    fs::copy(&efi, fat.join("EFI/BOOT").join(efi.file_name().unwrap()))?;
    fs::write(fat.join("limine.conf"), limine_config(case))?;
    // These paths belong to this invocation only; never modify a boot image.
    for path in [
        fat.join("kernel"),
        fat.join("limine.conf"),
        fat.join("EFI/BOOT").join(efi.file_name().unwrap()),
    ] {
        let mut permissions = fs::metadata(&path)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)?;
    }
    eprintln!("FAT directory: {}", fat.display());
    Ok(fat)
}
fn limine_config(case: ImageCase) -> String {
    let mut config =
        "timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n".to_owned();
    if case == ImageCase::Display {
        config.push_str("    resolution: 1024x768x32\n");
    }
    config
}
// Keep the lifecycle classifier unchanged; negative images add stricter
// acceptance and can never reinterpret ordinary TEST FAIL as expected success.
fn classify_image(
    arch: Arch,
    case: ImageCase,
    code: Option<i32>,
    serial: &str,
    timed_out: bool,
    lifecycle: &xtask::Lifecycle,
) -> std::result::Result<xtask::Verdict, String> {
    let actual = classify(arch, code, serial, timed_out, lifecycle)?;
    if actual != case.expected() {
        return Err(format!(
            "expected {:?}, observed {actual:?}",
            case.expected()
        ));
    }
    if let ImageCase::Memory(memory) = case {
        if lifecycle.rejected_event
            || lifecycle.shutdowns.len() > 1
            || lifecycle
                .shutdowns
                .iter()
                .any(|reason| reason != "guest-shutdown")
        {
            return Err(format!(
                "negative probe has rejected lifecycle: {lifecycle:?}"
            ));
        }
        classify_memory_probe(arch, memory, serial)?;
    }
    Ok(actual)
}

fn boot(
    root: &Path,
    invocation: &Path,
    arch: Arch,
    fat: &Path,
    case: ImageCase,
    timeout: Duration,
) -> Result<()> {
    let expected = case.expected();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let logs = invocation.join(format!(
        "{}-{}-{stamp}-{}",
        arch.name(),
        case.id(),
        std::process::id()
    ));
    fs::create_dir_all(&logs)?;
    eprintln!("Boot evidence: {}", logs.display());
    for name in ["source-manifest.json", "provenance.txt"] {
        fs::copy(invocation.join(name), logs.join(name))?;
    }
    let case_provenance = format!(
        "case={case:?}\nfeature={:?}\nexpected={expected:?}\n",
        case.feature()
    );
    let provenance = fs::read_to_string(logs.join("provenance.txt"))?;
    fs::write(
        logs.join("provenance.txt"),
        format!("{case_provenance}{provenance}"),
    )?;
    fs::copy(
        fat.parent().unwrap().join("build-command.txt"),
        logs.join("build-command.txt"),
    )?;
    let mut image_files = vec![fat.join("kernel"), fat.join("limine.conf")];
    for file in fs::read_dir(fat.join("EFI/BOOT"))? {
        image_files.push(file?.path());
    }
    let mut hash_command = Command::new("sha256sum");
    hash_command.current_dir(fat);
    for path in &image_files {
        hash_command.arg(path.strip_prefix(fat)?);
    }
    let hashes = hash_command.output()?;
    if !hashes.status.success() {
        return Err("image hashing failed".into());
    }
    fs::write(logs.join("image.sha256"), hashes.stdout)?;
    let (code, vars) = match arch {
        Arch::Aarch64 => (
            "/usr/share/AAVMF/AAVMF_CODE.fd",
            "/usr/share/AAVMF/AAVMF_VARS.fd",
        ),
        Arch::X86_64 => (
            "/usr/share/OVMF/OVMF_CODE_4M.fd",
            "/usr/share/OVMF/OVMF_VARS_4M.fd",
        ),
    };
    let mut hashes = String::new();
    for path in [code, vars] {
        hashes.push_str(&verify(
            Path::new(path),
            pin(Path::new(path).file_name().unwrap().to_str().unwrap()),
        )?);
    }
    fs::write(logs.join("firmware.sha256"), hashes)?;
    let vars_copy = logs.join("VARS.fd");
    fs::copy(vars, &vars_copy)?;
    let mut args = qemu_args_for_case(arch, fat, Path::new(code), &vars_copy, case);
    if arch == Arch::X86_64 {
        checked(
            Command::new("python3")
                .arg(root.join("board/qemu-q35/spcr.py"))
                .arg(&logs),
        )?;
        let serial = args.iter().position(|a| a == "-serial").unwrap();
        args.drain(serial..serial + 2);
        args.extend(
            fs::read_to_string(logs.join("uart.args"))?
                .lines()
                .map(str::to_owned),
        );
    }
    let binary = if arch == Arch::X86_64 {
        // Freeze and verify the executable and every ROM input before launch.
        // No PATH fallback can silently select TCG without deadline support.
        let installation = env::var_os("QEMU_DEADLINE_ROOT").map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").expect("HOME required"))
                .join("qemu-tsc-deadline-invtsc"));
        let binary = logs.join("qemu-system-x86_64");
        fs::copy(installation.join("build/qemu-system-x86_64"), &binary)?;
        fs::write(logs.join("qemu-binary.sha256"), verify(&binary, pin("qemu_deadline_binary"))?)?;
        let mut permissions = fs::metadata(&binary)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&binary, permissions)?;
        let roms = logs.join("qemu-roms");
        let manifest = logs.join("qemu-roms.json");
        checked(Command::new("python3").arg("-c").arg(include_str!("../snapshot.py"))
            .arg(installation.join("src/qemu-8.2.2/pc-bios"))
            .arg(&roms).arg(&manifest))?;
        fs::write(logs.join("qemu-roms.sha256"), verify(&manifest, pin("qemu_deadline_rom_manifest"))?)?;
        args.extend(["-L".into(), roms.to_string_lossy().into_owned()]);
        binary
    } else {
        PathBuf::from(format!("qemu-system-{}", arch.name()))
    };
    let mut cmd = Command::new(&binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(fs::File::create(logs.join("serial.log"))?)
        .stderr(fs::File::create(logs.join("qemu.stderr.log"))?);
    fs::write(logs.join("command.txt"), format!("{cmd:?}\n"))?;
    let version = Command::new(&binary).arg("--version").output()?;
    fs::write(logs.join("qemu-version.txt"), version.stdout)?;
    let outcome = if case == ImageCase::Display {
        xtask::qmp::run_display_qmp(
            &mut cmd,
            timeout,
            &logs.join("qmp.jsonl"),
            &logs.join("serial.log"),
            &logs.join("display.ppm"),
        )
    } else {
        xtask::qmp::run_qmp(&mut cmd, timeout, &logs.join("qmp.jsonl")).map(
            |(completion, lifecycle)| {
                (
                    completion,
                    lifecycle,
                    xtask::display::DisplayEvidence::default(),
                )
            },
        )
    };
    let (completion, lifecycle, display_evidence) = match outcome {
        Ok(result) => result,
        Err(error) => {
            fs::write(
                logs.join("result.txt"),
                format!("case={case:?}\nexpected={expected:?}\nQMP/process error: {error}\n"),
            )?;
            return Err(error.into());
        }
    };
    let serial = fs::read_to_string(logs.join("serial.log"))?;
    let verdict = if case == ImageCase::Display {
        xtask::display::classify_display(
            completion.status.code(),
            &serial,
            completion.timed_out,
            &lifecycle,
            &display_evidence,
        )
    } else {
        classify_image(
            arch,
            case,
            completion.status.code(),
            &serial,
            completion.timed_out,
            &lifecycle,
        )
    };
    if case == ImageCase::Display && logs.join("display.ppm").is_file() {
        let hashes = Command::new("sha256sum")
            .current_dir(&logs)
            .arg("display.ppm")
            .output()?;
        if !hashes.status.success() {
            return Err("screenshot hashing failed".into());
        }
        fs::write(logs.join("display.sha256"), hashes.stdout)?;
    }
    fs::write(
        logs.join("result.txt"),
        format!(
            "case={case:?}\nexpected={expected:?}\nexit={:?}\ntimeout={}\nlifecycle={lifecycle:?}\ndisplay={display_evidence:?}\nresult={verdict:?}\n",
            completion.status.code(),
            completion.timed_out
        ),
    )?;
    let actual = verdict.map_err(|e| format!("{e}; logs: {}", logs.display()))?;
    if actual != expected {
        return Err(format!(
            "expected {expected:?}, observed {actual:?}; logs: {}",
            logs.display()
        )
        .into());
    }
    for script in ["test-boot-state.py", "test-memory-takeover.py"] {
        if script == "test-memory-takeover.py" && !case.requires_takeover() {
            continue;
        }
        checked(
            Command::new("python3")
                .arg(root.join("scripts").join(script))
                .arg(arch.name())
                .arg(logs.join("serial.log")),
        )?;
    }
    if matches!(
        case,
        ImageCase::Pass
            | ImageCase::DeliberateFail
            | ImageCase::ComponentFatal
            | ImageCase::Display
    ) {
        checked(
            Command::new("python3")
                .arg(root.join("scripts/test-filesystem.py"))
                .arg(logs.join("serial.log")),
        )?;
        checked(
            Command::new("python3")
                .arg(root.join("scripts/test-component.py"))
                .arg(case.id())
                .arg(logs.join("serial.log")),
        )?;
    }
    if matches!(case, ImageCase::Pass | ImageCase::DeliberateFail | ImageCase::Display) {
        checked(Command::new("python3")
            .arg(root.join("scripts/test-frames.py"))
            .arg(logs.join("serial.log")))?;
        checked(Command::new("python3")
            .arg(root.join("scripts/test-timer.py"))
            .arg(logs.join("serial.log")))?;
    }
    if matches!(case, ImageCase::Pass | ImageCase::Display) {
        checked(Command::new("python3")
            .arg(root.join("scripts/test-runtime.py"))
            .arg(logs.join("serial.log")))?;
        checked(Command::new("python3")
            .arg(root.join("scripts/test-acpi-runtime.py"))
            .arg(logs.join("serial.log")))?;
    }
    println!(
        "{} {} {expected:?}: verified serial and case-specific evidence; {}",
        arch.name(),
        case.id(),
        logs.display()
    );
    Ok(())
}
fn record_provenance(invocation: &Path) -> Result<()> {
    let mut provenance = format!(
        "toolchain={TOOLCHAIN}\nsource=source/ (exact copied bytes in source-manifest.json)\n"
    );
    let commands = [
        vec![
            "rustup".to_owned(),
            "run".into(),
            TOOLCHAIN.into(),
            "rustc".into(),
            "-vV".into(),
        ],
        vec![
            "rustup".to_owned(),
            "run".into(),
            TOOLCHAIN.into(),
            "cargo".into(),
            "-vV".into(),
        ],
        vec![
            env::var("CLANG").unwrap_or_else(|_| "clang".into()),
            "--version".into(),
        ],
        vec![
            env::var("LLVM_AR").unwrap_or_else(|_| "llvm-ar".into()),
            "--version".into(),
        ],
        vec!["uname".into(), "-a".into()],
        vec![
            "sha256sum".into(),
            format!("/proc/{}/exe", std::process::id()),
            invocation
                .join("source-manifest.json")
                .to_string_lossy()
                .into_owned(),
        ],
    ];
    for args in commands {
        let out = Command::new(&args[0]).args(&args[1..]).output()?;
        if !out.status.success() {
            return Err(format!("provenance command failed: {args:?}").into());
        }
        provenance.push_str(&format!("\n{args:?}\n{}", String::from_utf8(out.stdout)?));
    }
    // Record build-affecting overrides, without dumping unrelated credentials.
    for (key, value) in env::vars() {
        if key.starts_with("CARGO_TARGET_")
            || key.starts_with("CARGO_PROFILE_")
            || [
                "RUSTFLAGS",
                "CARGO_ENCODED_RUSTFLAGS",
                "RUSTC",
                "RUSTC_WRAPPER",
                "RUSTC_WORKSPACE_WRAPPER",
                "RUSTUP_HOME",
                "CARGO_HOME",
                "CLANG",
                "LLVM_AR",
                "CC",
                "CFLAGS",
                "PATH",
            ]
            .contains(&key.as_str())
        {
            provenance.push_str(&format!("\nenv {key}={value:?}"));
        }
    }
    fs::write(invocation.join("provenance.txt"), provenance)?;
    Ok(())
}
fn architecture_check(root: &Path) -> Result<()> {
    checked(
        Command::new("python3")
            .arg(root.join("scripts/arch-check.py"))
            .arg("--root")
            .arg(root),
    )
}
fn host_checks(root: &Path) -> Result<()> {
    checked(
        Command::new("rustup")
            .args([
                "run",
                TOOLCHAIN,
                "cargo",
                "test",
                "--locked",
                "-p",
                "xtask",
                "-p",
                "aluminos-acpi",
                "-p",
                "aluminos-serial",
                "-p",
                "aluminos-memory",
                "-p",
                "aluminos-platform-tests",
                "-p",
                "aluminos-platform",
                "-p",
                "aluminos-filesystem",
                "-p",
                "aluminos-scene",
                "-p",
                "aluminos-display",
                "-p",
                "aluminos-pci",
            ])
            .current_dir(root),
    )?;
    checked(Command::new("cargo")
        .args(["test", "--locked", "-p", "aluminos-acpi", "--features", "host-fixtures", "--test", "mock_host"])
        .current_dir(root))?;
    for script in [
        "test-spcr.py",
        "test-arch-check.py",
        "test-memory-feature-selection.py",
        "test-component-evidence.py",
    ] {
        checked(Command::new("python3").arg(root.join("scripts").join(script)))?;
    }
    checked(Command::new("python3").arg(root.join("xtask/test_snapshot.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_display.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_remote_display.py")))?;
    architecture_check(root)
}
fn main() {
    if let Err(e) = run() {
        eprintln!("xtask: {e}");
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    let action = args
        .next()
        .ok_or("usage: cargo xtask build|test --target aarch64|x86_64|all [--timeout SECONDS] [--case CASE]")?;
    if ["demo", "bench", "run"].contains(&action.as_str()) {
        return Err(format!("{action} is not implemented; M0 host harness only").into());
    }
    if !["build", "test", "host-test", "arch-check"].contains(&action.as_str()) {
        return Err(format!("unknown command {action}").into());
    }
    let mut target = "all".to_owned();
    let mut timeout = Duration::from_secs(120);
    let mut selected_case = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--target" => target = args.next().ok_or("missing --target value")?,
            "--case" => {
                let id = args.next().ok_or("missing --case value")?;
                selected_case = Some(
                    ImageCase::ALL
                        .into_iter()
                        .find(|case| case.id() == id)
                        .ok_or("invalid image case")?,
                );
            }
            "--timeout" => {
                let seconds = args.next().ok_or("missing timeout")?.parse::<u64>()?;
                if seconds == 0 {
                    return Err("timeout must be positive".into());
                }
                timeout = Duration::from_secs(seconds);
            }
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let arches = match target.as_str() {
        "aarch64" => vec![Arch::Aarch64],
        "x86_64" => vec![Arch::X86_64],
        "all" => vec![Arch::Aarch64, Arch::X86_64],
        _ => return Err("invalid target".into()),
    };
    enforce_runner()?;
    let root = root();
    if action == "arch-check" {
        return architecture_check(&root);
    }
    let host_result = if action == "test" || action == "host-test" {
        host_checks(&root)
    } else {
        Ok(())
    };
    if action == "host-test" {
        return host_result;
    }
    if let Err(error) = &host_result {
        eprintln!("Host checks failed: {error}; collecting guest diagnostics; overall result remains failure");
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let invocation = root
        .join("target/xtask/logs")
        .join(format!("run-{stamp}-{}", std::process::id()));
    fs::create_dir_all(invocation.parent().unwrap())?;
    fs::create_dir(&invocation)?;
    fs::write(
        invocation.join("host-result.txt"),
        format!("{host_result:?}\n"),
    )?;
    let source = invocation.join("source");
    checked(
        Command::new("python3")
            .arg("-c")
            .arg(include_str!("../snapshot.py"))
            .arg(&root)
            .arg(&source)
            .arg(invocation.join("source-manifest.json")),
    )?;
    record_provenance(&invocation)?;
    for arch in arches {
        let cases: &[ImageCase] = if let Some(case) = &selected_case {
            std::slice::from_ref(case)
        } else if action == "test" {
            &ImageCase::ALL
        } else {
            &[ImageCase::Pass]
        };
        for &case in cases {
            let fat = build(&source, &invocation, arch, case)?;
            if action == "test" {
                boot(&source, &invocation, arch, &fat, case, timeout)?;
            }
        }
    }
    host_result
}

#[cfg(test)]
mod evidence_tests {
    use super::*;
    #[test]
    fn display_resolution_is_entry_local_and_case_specific() {
        assert_eq!(limine_config(ImageCase::Display), "timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n    resolution: 1024x768x32\n");
        for case in ImageCase::ALL {
            assert_eq!(
                limine_config(case).contains("resolution:"),
                case == ImageCase::Display
            );
        }
    }
    #[test]
    fn negative_images_require_pass_board_exit_and_clean_lifecycle() {
        let serial = "AluminOS: BOOT-STATE end support=unvalidated\nAluminOS: ABI stack aligned=true\nAluminOS: MEMORY-PROBE v=1 case=capacity arch=x86_64 phase=pre event=begin\nAluminOS: MEMORY-PROBE v=1 case=capacity arch=x86_64 phase=pre event=reject stage=build error=capacity root0-before=0x0000000000001000 root1-before=0x0000000000000000 root0-after=0x0000000000001000 root1-after=0x0000000000000000 activation-calls=0 injection-count=1\nAluminOS: MEMORY-PROBE v=1 case=capacity arch=x86_64 phase=pre event=pass\nAluminOS: TEST PASS\n";
        let case = ImageCase::Memory(xtask::MemoryCase::Capacity);
        let clean = xtask::Lifecycle::default();
        assert_eq!(
            classify_image(Arch::X86_64, case, Some(33), serial, false, &clean),
            Ok(xtask::Verdict::Pass)
        );
        for code in [None, Some(0), Some(35)] {
            assert!(classify_image(Arch::X86_64, case, code, serial, false, &clean).is_err());
        }
        assert!(classify_image(Arch::X86_64, case, Some(33), serial, true, &clean).is_err());
        let reset = xtask::Lifecycle {
            rejected_event: true,
            shutdowns: vec![],
        };
        assert!(classify_image(Arch::X86_64, case, Some(33), serial, false, &reset).is_err());
        for reason in ["guest-reset", "guest-panic", "host-signal"] {
            let bad = xtask::Lifecycle {
                rejected_event: false,
                shutdowns: vec![reason.into()],
            };
            assert!(classify_image(Arch::X86_64, case, Some(33), serial, false, &bad).is_err());
        }
        assert!(classify_image(
            Arch::X86_64,
            case,
            Some(35),
            "AluminOS: TEST FAIL\n",
            false,
            &clean
        )
        .is_err());
        assert_eq!(
            classify_image(
                Arch::X86_64,
                ImageCase::DeliberateFail,
                Some(35),
                "AluminOS: TEST FAIL\n",
                false,
                &clean
            ),
            Ok(xtask::Verdict::Fail)
        );
    }
    #[test]
    fn provenance_records_actual_tools_and_source_manifest() {
        let dir = env::temp_dir().join(format!("aluminos-provenance-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("source-manifest.json"), "{}\n").unwrap();
        record_provenance(&dir).unwrap();
        let text = fs::read_to_string(dir.join("provenance.txt")).unwrap();
        assert!(text.contains("rustc 1."));
        assert!(text.contains("clang version"));
        assert!(text.contains("source-manifest.json"));
        assert!(text.contains(&format!("/proc/{}/exe", std::process::id())));
        fs::remove_dir_all(dir).unwrap();
    }
}
