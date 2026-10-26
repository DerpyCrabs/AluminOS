use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use xtask::{Arch, Verdict, classify, qemu_args};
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
fn build(root: &Path, invocation: &Path, arch: Arch, fail: bool) -> Result<PathBuf> {
    let variant = if fail { "fail" } else { "pass" };
    let output = invocation.join("build").join(arch.name()).join(variant);
    let fat = output.join("fat");
    fs::create_dir_all(fat.join("EFI/BOOT"))?;
    let efi = limine(root, arch)?;
    let mut cmd = Command::new("rustup");
    cmd.args(["run", TOOLCHAIN, "cargo"]);
    cmd.current_dir(root)
        .args([
            "rustc",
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
    if fail {
        cmd.args(["--features", "test-fail"]);
    }
    // kernel/build.rs owns architecture linker scripts and linker settings.
    fs::write(output.join("build-command.txt"), format!("{cmd:?}\n"))?;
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
    fs::write(
        fat.join("limine.conf"),
        "timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n",
    )?;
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
fn boot(
    root: &Path,
    invocation: &Path,
    arch: Arch,
    fat: &Path,
    expected: Verdict,
    timeout: Duration,
) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let logs = invocation.join(format!(
        "{}-{expected:?}-{stamp}-{}",
        arch.name(),
        std::process::id()
    ));
    fs::create_dir_all(&logs)?;
    eprintln!("Boot evidence: {}", logs.display());
    for name in ["source-manifest.json", "provenance.txt"] {
        fs::copy(invocation.join(name), logs.join(name))?;
    }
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
    let mut args = qemu_args(arch, fat, Path::new(code), &vars_copy);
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
    let binary = format!("qemu-system-{}", arch.name());
    let mut cmd = Command::new(&binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(fs::File::create(logs.join("serial.log"))?)
        .stderr(fs::File::create(logs.join("qemu.stderr.log"))?);
    fs::write(logs.join("command.txt"), format!("{cmd:?}\n"))?;
    let version = Command::new(&binary).arg("--version").output()?;
    fs::write(logs.join("qemu-version.txt"), version.stdout)?;
    let (completion, lifecycle) =
        match xtask::qmp::run_qmp(&mut cmd, timeout, &logs.join("qmp.jsonl")) {
            Ok(result) => result,
            Err(error) => {
                fs::write(
                    logs.join("result.txt"),
                    format!("expected={expected:?}\nQMP/process error: {error}\n"),
                )?;
                return Err(error.into());
            }
        };
    let serial = fs::read_to_string(logs.join("serial.log"))?;
    let verdict = classify(
        arch,
        completion.status.code(),
        &serial,
        completion.timed_out,
        &lifecycle,
    );
    fs::write(
        logs.join("result.txt"),
        format!(
            "expected={expected:?}\nexit={:?}\ntimeout={}\nlifecycle={lifecycle:?}\nresult={verdict:?}\n",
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
        checked(
            Command::new("python3")
                .arg(root.join("scripts").join(script))
                .arg(arch.name())
                .arg(logs.join("serial.log")),
        )?;
    }
    println!(
        "{} {expected:?}: verified serial and board exit; {}",
        arch.name(),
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
            ])
            .current_dir(root),
    )?;
    for script in ["test-spcr.py", "test-arch-check.py"] {
        checked(Command::new("python3").arg(root.join("scripts").join(script)))?;
    }
    checked(Command::new("python3").arg(root.join("xtask/test_snapshot.py")))?;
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
        .ok_or("usage: cargo xtask build|test --target aarch64|x86_64|all [--timeout SECONDS]")?;
    if ["demo", "bench", "run"].contains(&action.as_str()) {
        return Err(format!("{action} is not implemented; M0 host harness only").into());
    }
    if !["build", "test", "host-test", "arch-check"].contains(&action.as_str()) {
        return Err(format!("unknown command {action}").into());
    }
    let mut target = "all".to_owned();
    let mut timeout = Duration::from_secs(120);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--target" => target = args.next().ok_or("missing --target value")?,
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
    if action == "test" || action == "host-test" {
        host_checks(&root)?;
    }
    if action == "host-test" {
        return Ok(());
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let invocation = root
        .join("target/xtask/logs")
        .join(format!("run-{stamp}-{}", std::process::id()));
    fs::create_dir_all(invocation.parent().unwrap())?;
    fs::create_dir(&invocation)?;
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
        let fat = build(&source, &invocation, arch, false)?;
        if action == "test" {
            boot(&source, &invocation, arch, &fat, Verdict::Pass, timeout)?;
            let fail = build(&source, &invocation, arch, true)?;
            boot(&source, &invocation, arch, &fail, Verdict::Fail, timeout)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod evidence_tests {
    use super::*;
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
