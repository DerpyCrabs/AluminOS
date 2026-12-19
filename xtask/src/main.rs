use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use xtask::Arch;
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
fn runner_allowed(host: &str) -> bool {
    matches!(
        host,
        "spark-13c3" | "spark-a862" | "spark-acb5" | "lunarempire" | "thinkpad"
    )
}
fn enforce_runner() -> Result<()> {
    let hostname = String::from_utf8(Command::new("hostname").output()?.stdout)?;
    if !runner_allowed(hostname.trim()) {
        return Err(format!(
            "run builds and tests through scripts/remote.sh on a configured runner: {}",
            hostname.trim()
        )
        .into());
    }
    Ok(())
}
fn limine(root: &Path, arch: Arch) -> Result<PathBuf> {
    let cache = root.join("target/xtask/deps/limine-12.9.4");
    fs::create_dir_all(&cache)?;
    let name = match arch {
        Arch::Aarch64 => "BOOTAA64.EFI",
        Arch::X86_64 => "BOOTX64.EFI",
    };
    cached_limine_efi(&cache, name, pin(name), pin("limine_sha256"), || limine_archive(&cache))
}

fn limine_archive(cache: &Path) -> Result<PathBuf> {
    let archive = cache.join("limine-binary.tar.xz");
    if !archive.exists() {
        let part = cache.join(format!("download-{}.part", std::process::id()));
        if let Some(source) = std::env::var_os("ALUMINOS_LIMINE_ARCHIVE") {
            // Reuse authenticated bytes when the release server is unavailable.
            // The copied build input is verified again below before publication.
            verify(Path::new(&source), pin("limine_sha256"))?;
            fs::copy(source, &part)?;
        } else { checked(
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
        )?; }
        verify(&part, pin("limine_sha256"))?;
        fs::rename(part, &archive)?;
    }
    Ok(archive)
}

fn cached_limine_efi(
    cache: &Path, name: &str, digest: &str, archive_digest: &str,
    archive: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    let directory = cache.join("limine-binary");
    let efi = directory.join(name);
    if efi.is_file() && verify(&efi, digest).is_ok() {
        return Ok(efi);
    }
    let archive = archive()?;
    verify(&archive, archive_digest)?;
    let stage = cache.join(format!("extract-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()));
    fs::create_dir(&stage)?;
    let publish = (|| -> Result<()> {
        checked(Command::new("tar").arg("xf").arg(&archive).arg("-C").arg(&stage))?;
        let extracted = stage.join("limine-binary").join(name);
        verify(&extracted, digest)?;
        fs::create_dir_all(&directory)?;
        fs::rename(extracted, &efi)?;
        Ok(())
    })();
    let cleanup = fs::remove_dir_all(stage);
    publish?;
    cleanup?;
    Ok(efi)
}
fn reject_shutdown_image(stop: Option<&str>, delay: Option<&str>) -> Result<()> {
    if stop.is_some() || delay.is_some() {
        return Err("shutdown is a runtime operation: send Ctrl+Alt+Delete to the ordinary system; ALUMINOS_MESA_STOP and ALUMINOS_MESA_STOP_MS no longer select an image".into());
    }
    Ok(())
}

fn machine_arch(name: &str) -> Result<Arch> {
    let inventory: serde_json::Value =
        serde_json::from_str(include_str!("../../scripts/machines.json"))?;
    let machine = inventory.get(name).ok_or("unknown machine")?;
    let arch = match machine["arch"].as_str() {
        Some("aarch64") => Arch::Aarch64,
        Some("x86_64") => Arch::X86_64,
        _ => return Err("unsupported machine ABI".into()),
    };
    Ok(arch)
}
fn system_build_env(cmd: &mut Command, root: &Path) {
    cmd.env("ALUMINOS_MESA_WORK", root.join("target/mesa"))
        .env("ALUMINOS_SDK_DIR", root.join("target/current-sdk"));
}

fn build(
    root: &Path,
    invocation: &Path,
    machine: &str,
    arch: Arch,
) -> Result<PathBuf> {
    reject_shutdown_image(
        env::var("ALUMINOS_MESA_STOP").ok().as_deref(),
        env::var("ALUMINOS_MESA_STOP_MS").ok().as_deref(),
    )?;
    checked(
        Command::new("python3")
            .args([
                "-B",
                "toolchains/mesa/build_target.py",
                "--work",
                "target/mesa",
            ])
            .current_dir(root),
    )?;
    let output = root.join("target/system").join(machine).join("build");
    let fat = output.join("fat");
    let efi = limine(root, arch)?;
    let mut cmd = Command::new("rustup");
    let native_x86 = arch == Arch::X86_64;
    let build_target = if native_x86 {
        root.join("arch/x86_64/x86_64-unknown-none.json")
    } else {
        PathBuf::from(arch.triple())
    };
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
        .arg(&build_target);
    if native_x86 {
        cmd.arg("-Zjson-target-spec");
    }
    // Cargo fingerprints include target, features, flags and compiler version.
    // Keep one target directory so every check reuses unchanged dependencies.
    let cargo_target = root.join("target");
    cmd.arg("--target-dir").arg(&cargo_target);
    // Shared services plus the selected device backend; no workload feature.
    system_build_env(&mut cmd, root);
    // kernel/build.rs owns architecture linker scripts and linker settings.
    fs::write(
        invocation.join("build-command.txt"),
        format!("machine={machine}\n{cmd:?}\n"),
    )?;
    checked(&mut cmd)?;
    checked(
        Command::new("python3")
            .arg(root.join("xtask/snapshot.py"))
            .arg("--verify")
            .arg(root)
            .arg(invocation.join("source-manifest.json")),
    )?;
    let kernel = cargo_target
        .join(arch.triple())
        .join("release/aluminos-kernel");
    checked(
        Command::new("python3")
            .arg(root.join("scripts/test-kernel-layout.py"))
            .arg(&kernel),
    )?;
    checked(
        Command::new("python3")
            .arg(root.join("toolchains/mesa/check_dispatch.py"))
            .arg(&kernel),
    )?;
    // Reuse one assembly directory. Invocation evidence retains manifests and
    // hashes; the machine publisher owns the bootable deployment generation.
    if output.exists() {
        fs::remove_dir_all(&output)?;
    }
    fs::create_dir_all(fat.join("EFI/BOOT"))?;
    let hashes = Command::new("sha256sum").arg(&kernel).output()?;
    if !hashes.status.success() {
        return Err("kernel hashing failed".into());
    }
    fs::write(invocation.join("browser-kernel.sha256"), hashes.stdout)?;
    fs::copy(&kernel, fat.join("kernel"))?;
    for (source, destination) in [
        ("fonts/Inter-Regular.ttf", "res/fonts/Inter-Regular.ttf"),
        ("fonts/Inter-Medium.ttf", "res/fonts/Inter-Medium.ttf"),
        ("fonts/Inter-SemiBold.ttf", "res/fonts/Inter-SemiBold.ttf"),
        ("fonts/Inter-Bold.ttf", "res/fonts/Inter-Bold.ttf"),
        ("fonts/Inter.LICENSE", "licenses/Inter.LICENSE"),
        ("wallpapers/forest.webp", "res/wallpapers/forest.webp"),
    ] {
        let path = fat.join(destination);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::copy(root.join("resources").join(source), path)?;
    }
    fs::copy(
        root.join("target/intel/firmware/70.53.0/LICENCE.iwlwifi_firmware"),
        fat.join("LICENCE.iwlwifi_firmware"),
    )?;
    // Preserve the exact ELF for debugging without another physical copy.
    // Future builds unlink assembly files before replacing them, so this
    // immutable evidence inode remains valid after publication/rebuild.
    fs::hard_link(fat.join("kernel"), invocation.join("browser-kernel.elf"))?;
    fs::copy(&efi, fat.join("EFI/BOOT").join(efi.file_name().unwrap()))?;
    fs::write(fat.join("limine.conf"), limine_config(arch))?;
    fs::write(
        fat.join("launch-contract"),
        xtask::launch::system_contract(arch),
    )?;
    let fixture = output.join("https");
    xtask::network::prepare(&fixture)?;
    xtask::network::write_modules(&fixture, &fat)?;
    for (name, _) in xtask::network::MODULES {
        let path = fat.join(name);
        let mut permissions = fs::metadata(&path)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)?;
    }
    // Assembly is separate from the published boot image.
    for path in [
        fat.join("kernel"),
        fat.join("launch-contract"),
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
fn limine_config(arch: Arch) -> String {
    let contract = xtask::launch::system_contract(arch);
    let version = (1..=6)
        .find(|version| {
            contract.starts_with(format!("AluminOS trusted launch v{version}\n").as_bytes())
        })
        .expect("supported launch contract version");
    let mut config = format!("timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n    module_path: boot():/launch-contract\n    module_string: aluminos-launch-v{version}\n");
    for (name, marker) in xtask::network::MODULES {
        config.push_str(&format!(
            "    module_path: boot():/{name}\n    module_string: {marker}\n"
        ));
    }
    config.push_str("    resolution: 1024x768x32\n");
    config
}
fn record_provenance(invocation: &Path) -> Result<()> {
    let mut provenance = format!(
        "toolchain={TOOLCHAIN}\nsource=working tree (hashes in source-manifest.json)\n"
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
                "ALUMINOS_DEADLINE_TRACE",
                "ALUMINOS_QEMU_PINNING",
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
    )?;
    checked(Command::new("python3").arg(root.join("tests/native-contract/check.py")))
}
fn clock_protocol_checks(root:&Path)->Result<()> {
    let protocol = root.join("target/x86-clock-protocol-tests");
    checked(Command::new("rustup").args(["run", TOOLCHAIN, "rustc", "--edition=2024", "--test"])
        .arg(root.join("arch/x86_64/wall_clock.rs")).arg("-o").arg(&protocol))?;
    checked(&mut Command::new(&protocol))?;
    Ok(())
}
fn matches_filter(filter: Option<&str>, name: &str) -> bool {
    filter.map_or(true, |pattern| name.contains(pattern))
}

fn run_python_scripts_parallel(root: &Path, scripts: &[(&str, &[&str])], filter: Option<&str>) -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::OnceLock;

    let selected: Vec<_> = scripts.iter().copied()
        .filter(|(name, _)| matches_filter(filter, name)).collect();
    let next = AtomicUsize::new(0);
    let failure = OnceLock::new();
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 8));
    std::thread::scope(|scope| {
        for _ in 0..workers.min(selected.len()) {
            scope.spawn(|| {
                while failure.get().is_none() {
                    let Some(&(name, args)) = selected.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let mut command = Command::new("python3");
                    command.current_dir(root).arg("-B");
                    if name.ends_with(".py") {
                        command.arg(name).args(args);
                    } else {
                        command.args(args).arg(name);
                    }
                    let error = match command.output() {
                        Ok(output) if output.status.success() => continue,
                        Ok(output) => format!("{name} failed ({})\nstdout:\n{}\nstderr:\n{}", output.status,
                            String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)),
                        Err(error) => format!("{name}: {error}"),
                    };
                    let _ = failure.set(error);
                }
            });
        }
    });
    if let Some(error) = failure.into_inner() { return Err(error.into()); }
    Ok(())
}

fn host_fixture_suite(filter: Option<&str>) -> Option<&'static str> {
    match filter {
        // The native tests need the five image and journal paths created
        // together by this runner. Cargo alone cannot supply those fixtures.
        Some("ext4" | "aluminos-ext4") => Some("toolchains/ext4/check.py"),
        _ => None,
    }
}

#[test]
fn ext4_host_filter_selects_fixture_preparation() {
    assert_eq!(host_fixture_suite(Some("aluminos-ext4")), Some("toolchains/ext4/check.py"));
    assert_eq!(host_fixture_suite(Some("aluminos-block")), None);
    assert_eq!(host_fixture_suite(None), None);
}

fn host_checks(root: &Path) -> Result<()> {
    let filter = std::env::var("ALUMINOS_HOST_TEST_FILTER").ok().filter(|s| !s.is_empty());
    let filter = filter.as_deref();
    if let Some(script) = host_fixture_suite(filter) {
        return checked(Command::new("python3").arg("-B").arg(root.join(script)).current_dir(root));
    }
    let rust = matches_filter(filter, "rust");
    let discovery: &[&str] = &["-m", "unittest", "discover", "-s"];
    let mut scripts: Vec<(&str, &[&str])> = vec![
        ("scripts/test-completion-event.py", &[]),
        ("tests/board-network-clock/test_clock.py", &[]),
        ("tests/desktop-ux/test_native_usb_audio.py", &[]),
        ("tests/desktop-ux/test_native_hda.py", &[]),
        ("scripts/test-spcr.py", &[]),
        ("scripts/test-arch-check.py", &[]),
        ("scripts/test-memory-feature-selection.py", &[]),
        ("scripts/test-component-evidence.py", &[]),
        ("scripts/test-replay-firmware.py", &[]),
        ("scripts/test-gpu-mode-profile.py", &[]),
        ("scripts/test-dma-namespace.py", &[]),
        ("xtask/test_memory_takeover.py", &[]),
        ("tests/desktop-ux/test_display.py", &[]),
        ("tests/desktop-ux/test_arm.py", &[]),
        ("tests/desktop-ux/test_sampling.py", &[]),
        ("tests/input-latency/test_compare_idle.py", &[]),
        ("tests/input-latency/test_cpu_cost.py", &[]),
        ("tests/desktop-media/test_primary_idle_handoff.py", &[]),
        ("tests/desktop-ux/test_launcher_locator.py", &[]),
        ("tests/desktop-ux/test_closed_frontend.py", &[]),
        ("tests/desktop-ux/test_backend_schema.py", &[]),
        ("tests/desktop-ux/test_clipboard_completion.py", &[]),
        ("tests/desktop-ux/test_fixture_admission.py", &[]),
        ("tests/desktop-ux/test_listing_ready.py", &[]),
        ("tests/desktop-ux/test_listing_navigation.py", &[]),
        ("tests/desktop-ux/test_strict_stop.py", &[]),
        ("tests/desktop-ux/test_audio_prefix.py", &[]),
        ("tests/desktop-ux/test_audio_baseline.py", &[]),
        ("tests/desktop-ux/test_retirement.py", &[]),
        ("tests/desktop-ux/test_topology.py", &[]),
        ("tests/desktop-ux/test_deadline.py", &[]),
        ("tests/desktop-ux/test_media_controls.py", &[]),
        ("tests/desktop-ux/test_userflow.py", &[]),
        ("tests/desktop-ux/test_stage_assets.py", &[]),
        ("tests/shell-layout", discovery),
        ("tests/shell-workspace", discovery),
        ("tests/shell-navigation", discovery),
        ("tests/shell-inflight", discovery),
        ("tests/shell-replay", discovery),
        ("tests/x86-platform/test_input_reports.py", &[]),
        ("tests/x86-platform/test_memcpy.py", &[]),
        ("xtask/test_report.py", &[]),
        ("xtask/test_snapshot.py", &[]),
        ("tests/build-pipeline", discovery),
        ("tests/desktop-media/test_audio_oracle.py", &[]),
        ("tests/desktop-media/test_video_oracle.py", &[]),
        ("tests/desktop-media/test_handoff_oracle.py", &[]),
        ("tests/desktop-media/test_mode_oracle.py", &[]),
        ("tests/desktop-media/test_idle_oracle.py", &[]),
        ("tests/desktop-media/test_idle_diagnostic.py", &[]),
        ("tests/desktop-media/test_primary_idle.py", &[]),
        ("tests/desktop-media/test_legacy_idle.py", &[]),
        ("tests/desktop-media/test_primary_idle_composed.py", &[]),
        ("tests/desktop-media/test_network_error.py", &[]),
        ("scripts/test-boot-archive.py", &[]),
        ("scripts/test-remote-control.py", &[]),
        ("toolchains/boot/test_install_physical.py", &[]),
        ("scripts/test-audio-capture-regression.py", &[]),
        ("tests/desktop-media/test_pcm_capture.py", &[]),
        ("xtask/test_display.py", &[]),
        ("xtask/test_remote_display.py", &[]),
        ("scripts/test-threads.py", &["--fixtures"]),
        ("scripts/test-cxx.py", &["--fixtures"]),
        ("tests/x86-platform/test_workspace_pixels.py", &[]),
        ("tests/x86-platform/test_workspace_fault.py", &[]),
        ("tests/x86-platform/test_clock_evidence.py", &[]),
        ("tests/x86-platform/test_clock_observer.py", &[]),
    ];
    if cfg!(target_arch = "x86_64") {
        scripts.push(("tests/desktop-ux/test_x86.py", &[]));
        scripts.push(("tests/x86-platform/test_clock_abi.py", &[]));
    }
    let packages = [
        "xtask",
        "aluminos-acpi",
        "aluminos-serial",
        "aluminos-memory",
        "aluminos-platform-tests",
        "aluminos-platform",
        "aluminos-filesystem",
        "aluminos-scene",
        "aluminos-desktop",
        "aluminos-display",
        "aluminos-audio",
        "aluminos-hda",
        "aluminos-usb",
        "aluminos-block",
        "aluminos-pci",
        "aluminos-input",
        "aluminos-virtio",
        "aluminos-interaction",
        "aluminos-text",
        "aluminos-font",
        "aluminos-scheduler",
        "aluminos-network",
        "aluminos-iwlwifi",
        "aluminos-tls",
        "aluminos-win64",
    ];
    let packages: Vec<_> = packages.into_iter()
        .filter(|name| rust || matches_filter(filter, name)).collect();
    let manifests = ["services/http/Cargo.toml", "tests/foreign-context/Cargo.toml",
        "tests/browser-input/Cargo.toml"];
    let arch = matches_filter(filter, "arch-check");
    if arch || !packages.is_empty() || manifests.iter().any(|name| matches_filter(filter, name)) {
        checked(Command::new("rustup").args(["run", TOOLCHAIN, "cargo", "fetch", "--locked"]).current_dir(root))?;
    }
    if rust || matches_filter(filter, "heap") {
        let heap_tests = root.join("target/heap-host-tests");
        checked(Command::new("rustc").args(["--edition=2024", "--test", "tests/heap/tests.rs", "-o"])
            .arg(&heap_tests).current_dir(root))?;
        checked(&mut Command::new(heap_tests))?;
    }
    for manifest in manifests {
        if rust || matches_filter(filter, manifest) {
            checked(Command::new("cargo").args(["test", "--offline", "--manifest-path", manifest]).current_dir(root))?;
        }
    }
    if rust || matches_filter(filter, "clock-protocol") {
        clock_protocol_checks(root)?;
    }
    if !packages.is_empty() {
        let mut cargo = Command::new("rustup");
        cargo.args(["run", TOOLCHAIN, "cargo", "test", "--locked"])
            .env("RUST_MIN_STACK", "33554432").current_dir(root);
        for package in packages {
            cargo.args(["-p", package]);
        }
        checked(&mut cargo)?;
    }
    if rust || matches_filter(filter, "aluminos-acpi") {
        checked(Command::new("cargo")
            .args(["test", "--locked", "-p", "aluminos-acpi", "--features", "host-fixtures", "--test", "mock_host"])
            .current_dir(root))?;
    }
    run_python_scripts_parallel(root, &scripts, filter)?;
    // These fixture tests bind fixed localhost ports (8443/18443) and must run serially.
    for script in [
        "xtask/test_https_fixture.py",
        "xtask/test_desktop_client_gateway.py",
        "xtask/test_navigation_fixture.py",
        "xtask/test_audio_fixture.py",
        "xtask/test_video_fixture.py",
    ] {
        if matches_filter(filter, script) {
            checked(Command::new("python3").arg("-B").arg(root.join(script)))?;
        }
    }
    for manifest in ["tests/text-guest/Cargo.toml", "tests/boot-https/Cargo.toml", "tests/https-guest/Cargo.toml"] {
        if rust || matches_filter(filter, manifest) {
            checked(Command::new("cargo").args(["test", "--manifest-path", manifest]).current_dir(root))?;
        }
    }
    if arch { architecture_check(root)?; }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("xtask: {e}");
        std::process::exit(1);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request<'a> {
    Build(&'a str, Arch),
    Run { machine: &'a str, gpu: Option<&'a str> },
    HostTest,
    ArchCheck,
}

fn parse_options(args: &[String]) -> Result<Request<'_>> {
    let mut args = args.iter().map(String::as_str);
    let action = args
        .next()
        .ok_or("expected build, run, host-test or arch-check")?;
    let system = match action {
        "build" | "run" => true,
        "host-test" | "arch-check" => false,
        _ => return Err(format!("unknown command {action}").into()),
    };
    let mut machine = None;
    let mut gpu = None;
    while let Some(arg) = args.next() {
        match arg {
            "--machine" if system && machine.is_none() => {
                machine = Some(args.next().ok_or("missing machine name")?);
            }
            "--target" if !system => {
                let target = args.next().ok_or("missing target")?;
                if !matches!(target, "aarch64" | "x86_64" | "all") {
                    return Err("invalid target".into());
                }
            }
            "--timeout" if action != "build" => {
                let seconds = args.next().ok_or("missing timeout")?.parse::<u64>()?;
                if seconds == 0 {
                    return Err("timeout must be positive".into());
                }
            }
            "--gpu" if action == "run" && gpu.is_none() => {
                gpu = args.next();
                if !matches!(gpu, Some("virtio" | "nvidia" | "intel")) {
                    return Err("invalid GPU selection".into());
                }
            }
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    if system {
        let name = machine.ok_or("build/run require --machine NAME")?;
        let arch = machine_arch(name)?;
        Ok(if action == "build" {
            Request::Build(name, arch)
        } else {
            if gpu.is_some() && !matches!(name, "mind" | "thinkpad") {
                return Err("GPU selection requires mind or thinkpad".into());
            }
            Request::Run { machine: name, gpu }
        })
    } else if action == "host-test" {
        Ok(Request::HostTest)
    } else {
        Ok(Request::ArchCheck)
    }
}

fn run() -> Result<()> {
    let requested: Vec<String> = env::args().skip(1).collect();
    if let [action, diagnostic, directory] = requested.as_slice() {
        let directory = Path::new(directory);
        if action == "verify-program-metrics" && diagnostic=="cxx-ext4" {
            let metrics=xtask::block::program_metrics(&fs::read_to_string(directory.join("serial.log"))?)?;
            fs::write(directory.join("ext4-workload.json"),serde_json::to_vec_pretty(&metrics)?)?;
            return Ok(());
        }
        if action == "verify-namespace-serial" {
            let persisted=match diagnostic.as_str() {"create"=>false,"reopen"=>true,_=>return Err("unknown namespace step".into())};
            let text=fs::read_to_string(directory.join("serial.log"))?;
            xtask::block::classify_namespace_records(&text,persisted,false)?;
            return Ok(());
        }
        if action == "prepare-block-fixture" {
            xtask::block::prepare_runtime_fixture(directory,diagnostic)?;
            return Ok(());
        }
        if action == "verify-block-fixture" {
            let serial = fs::read_to_string(directory.join("serial.log"))?;
            xtask::block::verify_runtime_fixture(directory, diagnostic, &serial)?;
            return Ok(());
        }
    }
    if matches!(requested.first().map(String::as_str), Some("verify-smp" | "verify-smp-memory" | "verify-smp-topology" | "verify-smp-personality" | "verify-smp-scheduler" | "verify-smp-runtime" | "verify-smp-deadlines")) {
        use std::io::Read;
        let [_, target] = requested.as_slice() else { return Err("expected SMP runtime target".into()) };
        let mut serial = String::new();
        std::io::stdin().read_to_string(&mut serial)?;
        if matches!(requested[0].as_str(), "verify-smp" | "verify-smp-topology") {
            match target.as_str() {
                "x86_64" => xtask::smp::validate_x86_tlb(&serial)?,
                "aarch64" => xtask::smp::validate_topology(&serial, 4)?,
                _ => return Err("unsupported SMP topology architecture".into()),
            }
            return Ok(());
        }
        if requested[0] == "verify-smp-personality" {
            let arch = match target.as_str() {
                "x86_64" => Arch::X86_64, "aarch64" => Arch::Aarch64,
                _ => return Err("unsupported SMP personality target".into()),
            };
            xtask::smp::validate_personality_records(&serial, arch)?;
            return Ok(());
        }
        if requested[0] == "verify-smp-memory" {
            match target.as_str() {
                "x86_64" => xtask::smp::validate_x86_memory(&serial)?,
                "aarch64" => xtask::smp::validate_memory(&serial)?,
                _ => return Err("unsupported SMP memory architecture".into()),
            }
            return Ok(());
        }
        if requested[0] == "verify-smp-scheduler" {
            match target.as_str() {
                "x86_64" => xtask::smp::validate_x86_scheduler(&serial)?,
                "aarch64" => xtask::smp::validate_scheduler(&serial)?,
                _ => return Err("unsupported SMP scheduler architecture".into()),
            }
            return Ok(());
        }
        if requested[0] == "verify-smp-deadlines" {
            xtask::smp::validate_deadlines(&serial, 4)?;
            return Ok(());
        }
        xtask::smp::validate_runtime_retirement(&serial, 4)?;
        match target.as_str() {
            "x86_64" => xtask::smp::validate_x86_reservation(&serial)?,
            "aarch64" => (),
            _ => return Err("unknown SMP runtime architecture".into()),
        }
        return Ok(());
    }
    if requested.first().map(String::as_str) == Some("verify-smp-host") {
        let [_, target] = requested.as_slice() else { return Err("expected SMP host target".into()) };
        use std::io::Read;
        let arch = match target.as_str() {
            "aarch64" => Arch::Aarch64, "x86_64" => Arch::X86_64,
            _ => return Err("unknown SMP host architecture".into()),
        };
        let mut serial = String::new();
        std::io::stdin().read_to_string(&mut serial)?;
        xtask::smp::validate_host(&serial,arch)?;
        return Ok(());
    }
    if let [action, diagnostic] = requested.as_slice() {
        if action == "input-diagnostic-commands" {
            let commands: Vec<_> = match diagnostic.as_str() {
                "input" => (0..xtask::input::COMMAND_COUNT).map(xtask::input::command).collect(),
                "text" => (0..xtask::text::COMMAND_COUNT).map(xtask::text::command).collect(),
                _ => return Err("unknown input diagnostic".into()),
            };
            let commands = commands.into_iter().collect::<Option<Vec<_>>>().ok_or("missing input command")?;
            println!("{}", serde_json::to_string(&commands)?);
            return Ok(());
        }
    }
    if requested.first().map(String::as_str) == Some("verify-memory-diagnostic") {
        use std::io::Read;
        let [_, target, diagnostic] = requested.as_slice() else { return Err("expected target and diagnostic".into()) };
        let arch = match target.as_str() {
            "x86_64" => Arch::X86_64, "aarch64" => Arch::Aarch64,
            _ => return Err("unknown memory diagnostic target".into()),
        };
        let mut serial = String::new();
        std::io::stdin().read_to_string(&mut serial)?;
        xtask::memory_probe::verify_runtime(arch, diagnostic, &serial)?;
        return Ok(());
    }
    if requested.first().map(String::as_str)==Some("verify-clock-evidence") {
        if requested.len()!=2{return Err("verify-clock-evidence requires one retained input JSON".into());}
        let input:serde_json::Value=serde_json::from_slice(&fs::read(&requested[1])?)?;
        println!("{}",xtask::clock_evidence::verify(&input)?);
        return Ok(());
    }

    let request = parse_options(&requested)?;
    let root = root();
    if matches!(request, Request::Build(..) | Request::Run { .. }) {
    }
    enforce_runner()?;
    let _build_lock = if matches!(request, Request::Run { .. }) {
        None
    } else {
        fs::create_dir_all(root.join("target/xtask"))?;
        let lock = fs::File::create(root.join("target/xtask/build.lock"))?;
        lock.lock()?;
        Some(lock)
    };
    let (name, arch) = match request {
        Request::Build(name, arch) => (name, arch),
        Request::Run { gpu, .. } => {
            let mut command = Command::new("python3");
            command.arg(root.join("scripts/machine.py")).args(&requested);
            if let Some(device) = gpu {
                command.env("ALUMINOS_INTEL_GPU", if device == "intel" { "1" } else { "0" });
            }
            return checked(&mut command);
        }
        Request::ArchCheck => {
            architecture_check(&root)?;
            return checked(Command::new("python3").arg(root.join("scripts/test-arch-check.py")));
        }
        Request::HostTest => {
            checked(
                Command::new("python3")
                    .arg("-B")
                    .arg(root.join("scripts/test-runner-spans.py")),
            )?;
            return host_checks(&root);
        }
    };
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let invocation = root
        .join("target/xtask/logs")
        .join(format!("run-{stamp}-{}", std::process::id()));
    fs::create_dir_all(invocation.parent().unwrap())?;
    fs::create_dir(&invocation)?;
    println!("Invocation: {}", invocation.display());
    let mut timings = xtask::timing::Timings::new(&invocation.join("timings.json"));
    fs::write(
        invocation.join("requested-command.json"),
        serde_json::to_vec_pretty(&requested)?,
    )?;
    fs::write(
        invocation.join("host-result.txt"),
        "Skipped: build only, no host suite claimed\n",
    )?;
    // Consumers resolve source references here; this is the live checkout, not a snapshot.
    std::os::unix::fs::symlink(&root, invocation.join("source"))?;
    checked(
        Command::new("python3")
            .arg(root.join("xtask/snapshot.py"))
            .arg("--record")
            .arg(&root)
            .arg(invocation.join("source-manifest.json")),
    )?;
    if arch == Arch::X86_64 {
        let input = env::var_os("ALUMINOS_NETWORK_CODE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                root.join("toolchains/firmware/evidence/artifacts/OVMF_CODE_4M.no-net.fd")
            });
        let frozen = invocation.join("network-firmware.fd");
        fs::copy(&input, &frozen)?;
        let hash = verify(&frozen, pin("OVMF_CODE_4M.no-net.fd"))?;
        fs::write(
            invocation.join("network-firmware.sha256"),
            format!("input={}\n{hash}", input.display()),
        )?;
        let mut permissions = fs::metadata(&frozen)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&frozen, permissions)?;
    }
    record_provenance(&invocation)?;
    timings.finish("prepare-inputs")?;
    build(&root, &invocation, name, arch)?;
    timings.finish("build-system")?;
    Ok(())
}

#[cfg(test)]
#[test]
fn limine_cache_verifies_reuses_and_repairs_efi() -> Result<()> {
    let cache = env::temp_dir().join(format!("limine-test-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()));
    let source = cache.join("source");
    let name = "BOOTX64.EFI";
    let member = Path::new("limine-binary").join(name);
    fs::create_dir_all(source.join("limine-binary"))?;
    fs::write(source.join(&member), b"abc")?;
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let archive = cache.join("fixture.tar.xz");
    checked(Command::new("tar").arg("cJf").arg(&archive).arg("-C").arg(source).arg(member))?;
    let hash = Command::new("sha256sum").arg(&archive).output()?;
    let hash = String::from_utf8(hash.stdout)?;
    let archive_digest = hash.split_whitespace().next().unwrap();
    let extract = || cached_limine_efi(&cache, name, digest, archive_digest, || Ok(archive.clone()));
    let efi = extract()?;
    assert_eq!(fs::read(&efi)?, b"abc");
    cached_limine_efi(&cache, name, digest, archive_digest, || panic!("cache hit opened archive"))?;
    fs::write(&efi, b"stale")?;
    assert!(cached_limine_efi(&cache, name, digest, "wrong", || Ok(archive.clone())).is_err());
    assert_eq!(fs::read(extract()?)?, b"abc");
    fs::remove_dir_all(cache)?;
    Ok(())
}

#[cfg(test)]
mod evidence_tests {
    use super::*;

    #[test]
    fn system_modules_match_the_machine_contract() {
        for (machine, arch, version) in [
            ("mind", Arch::X86_64, 3),
            ("thinkpad", Arch::X86_64, 3),
            ("spark-3", Arch::Aarch64, 6),
        ] {
            assert_eq!(machine_arch(machine).unwrap(), arch);
            let config = limine_config(arch);
            assert!(config.contains(&format!("module_string: aluminos-launch-v{version}\n")));
            assert_eq!(config.matches("module_string: aluminos-launch-").count(), 1);
            for (name, marker) in xtask::network::MODULES {
                assert!(config.contains(&format!(
                    "module_path: boot():/{name}\n    module_string: {marker}\n"
                )));
            }
            assert_eq!(config.matches("module_path:").count(), xtask::network::MODULES.len() + 1);
            assert!(config.contains("resolution: 1024x768x32\n"));
        }
    }
    #[test]
    fn commands_require_inventory_machines_and_keep_gpu_selection_at_runtime() {
        let parse = |args: &[&str]| {
            let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
            parse_options(&args).map(|request| match request {
                Request::Build(name, _) | Request::Run { machine: name, .. } => name.to_owned(),
                Request::ArchCheck | Request::HostTest => String::new(),
            })
        };
        for name in ["mind", "thinkpad", "spark-1", "spark-2", "spark-3"] {
            assert_eq!(parse(&["build", "--machine", name]).unwrap(), name);
            assert_eq!(
                parse(&["run", "--machine", name, "--timeout", "60"]).unwrap(),
                name
            );
        }
        assert!(parse(&["run", "--machine", "mind", "--gpu", "intel"]).is_ok());
        assert!(parse(&["run", "--machine", "spark-3", "--gpu", "intel"]).is_err());
        assert!(parse(&["run", "--machine", "mind", "--gpu", "nvidia", "--gpu", "intel"]).is_err());
        assert!(parse(&["run", "--machine", "mind", "--timeout", "0"]).is_err());
        assert!(parse(&["build", "--machine", "mind", "--gpu", "intel"]).is_err());
        assert!(parse(&["build", "--machine", "unknown"]).is_err());
        assert!(parse(&["run", "--target", "x86_64"]).is_err());
        assert!(parse(&["run", "--machine", "mind", "--application", "other"]).is_err());
        assert!(parse(&["host-test", "--target", "aarch64", "--timeout", "120"]).is_ok());
    }
    #[test]
    fn nvidia_shutdown_does_not_select_a_kernel_variant() {
        assert!(super::reject_shutdown_image(None, None).is_ok());
        for (stop, delay) in [
            (Some("1"), None),
            (Some("0"), None),
            (None, Some("25000")),
            (Some("1"), Some("25000")),
        ] {
            assert!(super::reject_shutdown_image(stop, delay).is_err());
        }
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

#[cfg(test)]
mod runner_regression {
    #[test]
    fn authorized_runners_only() {
        for host in [
            "lunarempire",
            "thinkpad",
            "spark-13c3",
            "spark-a862",
            "spark-acb5",
        ] {
            assert!(super::runner_allowed(host), "{host}");
        }
        for host in [
            "",
            "desktop",
            "spark-1",
            "spark-13c3.example",
            "spark-13c3\n",
        ] {
            assert!(!super::runner_allowed(host), "{host:?}");
        }
    }
}
