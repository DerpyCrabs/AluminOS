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
fn image_feature(arch:Arch,case:ImageCase)->Option<&'static str> {
    if arch==Arch::X86_64 && case==ImageCase::BrowserDesktopMedia && env::var("ALUMINOS_LOCAL_DESKTOP").as_deref()==Ok("1") {
        return Some("test-browser-local-desktop");
    }
    if case==ImageCase::BrowserAudio {
        let large=xtask::launch::audio_browser_memory().expect("audio memory")=="8192M";
        let controls=env::var("ALUMINOS_AUDIO_CONTROL_TEST").as_deref()==Ok("1");
        return Some(match (large,controls) {
            (true,true)=>"test-browser-audio-controls-large",(false,true)=>"test-browser-audio-controls",
            (true,false)=>"test-browser-audio-large",(false,false)=>"test-browser-audio",
        });
    }
    if arch==Arch::X86_64 && case==ImageCase::SmpMemory {Some("test-x86-smp-memory")}else{case.feature()}
}
fn local_desktop_build(action:&str,target:&str,case:Option<ImageCase>,selector:Option<&str>)->Result<bool> {
    match selector {
        None=>Ok(false),
        Some("1") if action=="build" && target=="x86_64" && case==Some(ImageCase::BrowserDesktopMedia)=>Ok(true),
        _=>Err("local desktop is an explicit x86 combined build; launch its separate native-host contract".into()),
    }
}
fn shell_input_feature(arch:Arch,case:ImageCase,selector:Option<&str>,shell:bool,other_url:bool)->Result<Option<&'static str>> {
    let Some(selector)=selector else{return Ok(None);};
    if selector!="1" || !matches!(arch,Arch::Aarch64|Arch::X86_64) || case!=ImageCase::BrowserGpu || !shell || other_url {
        return Err("shell input requires explicit ARM/x86 browser-gpu + ALUMINOS_SHELL=1 and no other URL diagnostic".into());
    }
    Ok(Some("test-browser-shell-input"))
}
fn derp_origin_allowed(arch:Arch,case:ImageCase)->bool {
    (arch==Arch::Aarch64 && case.is_diagnostic_browser())
        || (arch==Arch::X86_64 && matches!(case,ImageCase::BrowserGpu|ImageCase::BrowserDesktopMedia))
}
fn native_float_target(arch:Arch,case:ImageCase,negative:bool)->Result<bool> {
    if negative && (arch != Arch::X86_64 || case != ImageCase::Cxx) {
        return Err("softfloat negative control requires the explicit x86 Cxx smoke".into());
    }
    Ok(!negative && arch == Arch::X86_64 && (matches!(case,ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4|ImageCase::MesaNvidia|ImageCase::VkQuake) || case.is_browser()))
}
fn audio_platform_build_env(cmd:&mut Command,invocation:&Path,negative:bool) {
    cmd.env_remove("ALUMINOS_AUDIO_PLATFORM_OBJECT");
    if !negative {cmd.env("ALUMINOS_AUDIO_PLATFORM_OBJECT",invocation.join("audio-platform.o"));}
}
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
    ["spark-13c3", "spark-a862", "spark-acb5"].contains(&host)
}
fn host_runner_allowed(host: &str, action: &str, target: &str) -> bool {
    runner_allowed(host) || (host == "lunarempire" && target == "x86_64"
        && matches!(action, "host-test" | "arch-check"))
}

fn enforce_runner(action: &str, target: &str, case: Option<ImageCase>) -> Result<()> {
    let hostname = String::from_utf8(Command::new("hostname").output()?.stdout)?;
    let host = hostname.trim();
    if action=="run" && target=="x86_64" && case.is_some_and(|case|include_str!("../cpu-profiles.txt").lines().any(|profile|profile==case.id())) && host!="spark-a862" {
        return Err("x86 CPU profile requires spark-2; Mind is the GPU/VFIO runner".into());
    }
    if !host_runner_allowed(host, action, target)
        && !current_browser_runner_allowed(host,action,target,case,env::var_os("ALUMINOS_CURRENT_ENGINE").is_some())
        && !(host == "lunarempire" && action == "build" && target == "x86_64" && matches!(case,Some(ImageCase::Nvidia|ImageCase::NvidiaRetained|ImageCase::MesaNvidia|ImageCase::VkQuake|ImageCase::BrowserNvidia))) {
        return Err(
            format!("unsupported runner {host}; build/test require an authorized Spark").into(),
        );
    }
    Ok(())
}
fn current_browser_runner_allowed(host:&str,action:&str,target:&str,case:Option<ImageCase>,current:bool)->bool {
    current && host=="spark-a862" && action=="run" && target=="x86_64"
        && matches!(case,Some(ImageCase::BrowserExt4|ImageCase::Browser|ImageCase::BrowserGoogle))
}

fn limine(root: &Path, arch: Arch) -> Result<PathBuf> {
    let cache = root.join("target/xtask/deps/limine-12.9.4");
    fs::create_dir_all(&cache)?;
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
fn browser_fixture(arch: Arch, case: ImageCase, value: Option<&str>) -> Result<bool> {
    match value {
        None | Some("0") => Ok(false),
        Some("1") if arch==Arch::X86_64 && case==ImageCase::BrowserNvidia => Ok(true),
        _ => Err("ALUMINOS_BROWSER_FIXTURE=1 requires the x86 browser-nvidia profile".into()),
    }
}

fn current_engine_profile(action: &str, target: &str, case: Option<ImageCase>) -> bool {
    target == "x86_64" && (matches!(case, Some(ImageCase::Cxx | ImageCase::ProfileExt4 | ImageCase::CxxExt4 | ImageCase::GitExt4 | ImageCase::MesaNvidia | ImageCase::VkQuake | ImageCase::BrowserExt4 | ImageCase::Browser | ImageCase::BrowserGoogle))
        || (case == Some(ImageCase::BrowserNvidia) && action == "build"))
        && matches!(action, "build" | "run" | "test")
}

fn require_browser_engine(action:&str,case:Option<ImageCase>,current:bool,retired_selector:bool)->Result<()> {
    if retired_selector {return Err("retired browser archive selectors are unsupported; use ALUMINOS_CURRENT_ENGINE".into());}
    if matches!(action,"build"|"run"|"test") && case.is_some_and(ImageCase::is_browser) && !current {
        return Err("browser builds require ALUMINOS_CURRENT_ENGINE=manifest@sha256; the January engine is removed".into());
    }
    Ok(())
}

fn browser_stop_delay(enabled:bool,value:Option<&str>)->Result<u64> {
    if value.is_some() && !enabled {return Err("ALUMINOS_MESA_STOP_MS requires ALUMINOS_MESA_STOP=1".into());}
    let ms=value.unwrap_or("60000").parse::<u64>().map_err(|_|"invalid ALUMINOS_MESA_STOP_MS")?;
    if !(1000..=240000).contains(&ms) {return Err("ALUMINOS_MESA_STOP_MS must be 1000..240000".into());}
    Ok(ms)
}

fn require_native_browser_graphics(case:ImageCase,mesa:Option<&str>,skia:Option<&str>)->Result<()> {
    if case==ImageCase::BrowserNvidia && (mesa!=Some("1") || skia!=Some("1")) {
        return Err("current browser-nvidia requires ALUMINOS_MESA_BUILD=1 and ALUMINOS_SKIA_BUILD=1; its compositor waits for the native Skia renderer".into());
    }
    Ok(())
}

fn require_current_skia(current:bool)->Result<()> {
    if !current {return Err("Skia requires ALUMINOS_CURRENT_ENGINE; retired LibGfx adapters are removed".into());}
    Ok(())
}

fn build(root: &Path, invocation: &Path, inputs: &Path, arch: Arch, case: ImageCase) -> Result<PathBuf> {
    require_native_browser_graphics(case,env::var("ALUMINOS_MESA_BUILD").ok().as_deref(),env::var("ALUMINOS_SKIA_BUILD").ok().as_deref())?;
    let fixture=browser_fixture(arch,case,env::var("ALUMINOS_BROWSER_FIXTURE").ok().as_deref())?;
    match env::var("ALUMINOS_MESA_BUILD").ok().as_deref() {
        None | Some("0") => {},
        Some("1") if arch == Arch::X86_64 && matches!(case, ImageCase::Nvidia | ImageCase::Cxx | ImageCase::MesaNvidia | ImageCase::VkQuake | ImageCase::BrowserNvidia) => {
            checked(Command::new("python3").args(["-B", "toolchains/mesa/build_target.py", "--work", "target/mesa"]).current_dir(root))?;
        },
        _ => return Err("Mesa target build requires explicit x86_64 nvidia or cxx build and selector 0 or 1".into()),
    }
    match env::var("ALUMINOS_SKIA_BUILD").ok().as_deref() {
        None | Some("0") => {},
        Some("1") if arch==Arch::X86_64 && matches!(case,ImageCase::MesaNvidia|ImageCase::BrowserNvidia) && env::var("ALUMINOS_MESA_BUILD").as_deref()==Ok("1") => {
            // Skia and its adapter belong to the same authenticated current
            // engine package; no January LibGfx archive can enter this link.
            require_current_skia(env::var_os("ALUMINOS_CURRENT_ENGINE").is_some())?;
        },
        _ => return Err("Skia build requires x86 Mesa/browser-nvidia and ALUMINOS_MESA_BUILD=1".into()),
    }
    let mesa_stop=match env::var("ALUMINOS_MESA_STOP").ok().as_deref() {
        None | Some("0")=>false,
        Some("1") if arch==Arch::X86_64 && case==ImageCase::BrowserNvidia && env::var("ALUMINOS_MESA_BUILD").as_deref()==Ok("1")=>true,
        _=>return Err("ALUMINOS_MESA_STOP=1 requires the x86 browser-nvidia Mesa build".into()),
    };
    let stop_delay=browser_stop_delay(mesa_stop,env::var("ALUMINOS_MESA_STOP_MS").ok().as_deref())?;
    if matches!(case,ImageCase::MesaNvidia|ImageCase::VkQuake) && env::var("ALUMINOS_MESA_BUILD").as_deref()!=Ok("1") {return Err("mesa-nvidia requires ALUMINOS_MESA_BUILD=1".into());}
    let nak_probe=match env::var("ALUMINOS_NAK_PROBE").ok().as_deref() {
        None | Some("0")=>false,
        Some("1") if arch==Arch::X86_64 && case==ImageCase::Nvidia=>true,
        _=>return Err("NAK hardware probe requires explicit x86_64 nvidia image and selector 0 or 1".into()),
    };
    if nak_probe {
        checked(Command::new("python3").args(["-B","toolchains/mesa/check_nak.py","--work","target/mesa","--export-store"]).current_dir(root))?;
    }
    let variant = case.id();
    let output = invocation.join("build").join(arch.name()).join(variant);
    let fat = output.join("fat");
    fs::create_dir_all(fat.join("EFI/BOOT"))?;
    if nak_probe {
        fs::copy(root.join("target/mesa/nak-no-std-host/compute-image.bin"),output.join("compute-image.bin"))?;
        checked(Command::new("sha256sum").arg(output.join("compute-image.bin")))?;
    }

    let efi = limine(root, arch)?;
    let mut cmd = Command::new("rustup");
    // C/C++ uses the SysV SSE floating-point ABI. The upstream bare-metal
    // softfloat target also exports libm names, with an incompatible ABI.
    // Keep the existing non-native images on their original target.
    let native_x86 = native_float_target(arch,case,
        env::var("ALUMINOS_X86_SOFTFLOAT_NEGATIVE").ok().as_deref()==Some("1"))?;
    let build_target = if native_x86 {
        root.join("arch/x86_64/x86_64-unknown-none.json")
    } else { PathBuf::from(arch.triple()) };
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
    if case.uses_browser_audio() {
        audio_platform_build_env(&mut cmd,inputs,env::var("ALUMINOS_AUDIO_NEGATIVE").as_deref()==Ok("1"));
    }
    if case==ImageCase::BrowserDesktopMedia {
        let inputs=inputs.join("desktop-media-inputs");
        let metadata:serde_json::Value=serde_json::from_slice(&fs::read(inputs.join("inputs.json"))?)?;
        cmd.env("ALUMINOS_SHELL_COMPILE_COMMANDS",inputs.join("compile_commands.json"))
            .env("ALUMINOS_SHELL_ASSETS",inputs.join("assets"))
            .env("LD_LIBRARY_PATH",metadata["compiler_libraries"].as_str().ok_or("desktop compiler library path")?);
    }
    if native_x86 { cmd.arg("-Zjson-target-spec"); }
    // Cargo fingerprints include target, features, flags and compiler version.
    // Keep one target directory so every check reuses unchanged dependencies.
    let cargo_target = root.join("target");
    cmd.arg("--target-dir").arg(&cargo_target);
    if std::env::var("ALUMINOS_DERP_ORIGIN").is_ok() {
        if !derp_origin_allowed(arch,case) {
            return Err("derp compatibility requires ARM diagnostic browser or explicit x86 browser-gpu".into());
        }
        cmd.args(["--features", "test-browser-derp"]);
        if std::env::var("ALUMINOS_DERP_ROOT").ok().as_deref()==Some("1") {
            cmd.args(["--features", "test-browser-derp-root"]);
        }
    }
    if std::env::var("ALUMINOS_SHELL").ok().as_deref()==Some("1") {
        if !matches!(arch,Arch::Aarch64|Arch::X86_64) || !matches!(case,ImageCase::BrowserGpu|ImageCase::BrowserDesktopMedia) {return Err("shell requires explicit ARM/x86 browser-gpu or desktop-media profile".into());}
        cmd.args(["--features","test-browser-shell"]);
    }
    let input_selector=env::var("ALUMINOS_SHELL_INPUT").ok();
    let other_url=["ALUMINOS_DERP_ORIGIN","ALUMINOS_DERP_ROOT","ALUMINOS_INPUT_LATENCY","ALUMINOS_PAGE_LOAD"].iter().any(|name|env::var_os(name).is_some());
    if let Some(feature)=shell_input_feature(arch,case,input_selector.as_deref(),env::var("ALUMINOS_SHELL").as_deref()==Ok("1"),other_url)? {
        cmd.args(["--features",feature]);
    }
    if let Some(feature)=xtask::desktop_media::idle_feature(arch,case,env::var("ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS").ok().as_deref())? {
        cmd.args(["--features",feature]);
    }
    if let Some(feature)=xtask::desktop_media::idle_policy_feature(arch,case,env::var("ALUMINOS_NATIVE_IDLE_POLICY").ok().as_deref(),env::var("ALUMINOS_INPUT_LATENCY").as_deref()==Ok("1"))? {
        cmd.args(["--features",feature]);
    }
    if std::env::var("ALUMINOS_INPUT_LATENCY").ok().as_deref() == Some("1") {
        if !case.is_diagnostic_browser() { return Err("input latency requires diagnostic browser".into()); }
        cmd.args(["--features", "test-input-latency"]);
    }
    if std::env::var("ALUMINOS_PAGE_LOAD").ok().as_deref() == Some("1") {
        if !case.is_diagnostic_browser() { return Err("page-load metrics require diagnostic browser".into()); }
        cmd.args(["--features", "test-page-load"]);
    }
    if std::env::var("ALUMINOS_DEADLINE_TRACE").ok().as_deref() == Some("1") {
        if !matches!(case,ImageCase::BrowserSpeedometerSmp) {
            return Err("deadline trace requires an explicit SMP Speedometer diagnostic run".into());
        }
        cmd.args(["--features","test-deadline-trace"]);
    }
    if let Some(feature)=xtask::x86_wall_clock::select("build",arch,Some(case),env::var("ALUMINOS_X86_WALL_CLOCK").ok().as_deref(),env::var("ALUMINOS_SHELL").as_deref()==Ok("1"),env::var("ALUMINOS_SHELL_INPUT").as_deref()==Ok("1"),env::var_os("ALUMINOS_LOCAL_DESKTOP").is_some())? {
        cmd.args(["--features",feature]);
    }
    if let Some(feature) = image_feature(arch,case) {
        cmd.args(["--features", feature]);
    }
    if std::env::var("ALUMINOS_X86_SMP_NEGATIVE").ok().as_deref()==Some("1") {
        if arch!=Arch::X86_64 || case!=ImageCase::SmpMemory {return Err("negative shootdown requires explicit x86 smp-memory image".into());}
        cmd.args(["--features","test-x86-smp-memory-negative"]);
    }
    if nak_probe {
        cmd.args(["--features","test-nvidia-compute"])
            .env("ALUMINOS_NAK_IMAGE",output.join("compute-image.bin"));
    }
    if case==ImageCase::MesaNvidia && env::var("ALUMINOS_SKIA_BUILD").as_deref()==Ok("1") {
        cmd.args(["--features","test-skia-nvidia"]);
    }
    if matches!(case,ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4|ImageCase::MesaNvidia|ImageCase::VkQuake) {
        if env::var("ALUMINOS_MESA_BUILD").as_deref() == Ok("1") {
            cmd.args(["--features", if case==ImageCase::VkQuake {"native-mesa"}else{"test-mesa"}])
                .env("ALUMINOS_MESA_WORK", root.join("target/mesa"));
        }
        if env::var_os("ALUMINOS_CURRENT_ENGINE").is_some() {
            cmd.args(["--features", "test-cxx-threads"]);
        }
        cmd.env("ALUMINOS_CXX_INPUTS", inputs.join("cxx-inputs"));
    }
    if case==ImageCase::BrowserNvidia && env::var("ALUMINOS_MESA_BUILD").as_deref()==Ok("1") {
        if mesa_stop {cmd.env("ALUMINOS_MESA_STOP_MS",stop_delay.to_string());}
        cmd.args(["--features",if mesa_stop {"test-browser-mesa-stop"} else {"test-browser-mesa"}]).env("ALUMINOS_MESA_WORK",root.join("target/mesa"));
        if env::var("ALUMINOS_SKIA_BUILD").as_deref()==Ok("1") {cmd.args(["--features","test-browser-skia"]);}
    }
    if fixture {cmd.args(["--features","test-browser-fixture"]);}
    if case.is_browser() {
        cmd.env("ALUMINOS_BROWSER_INPUTS", inputs.join("browser-inputs"));
    }
    // kernel/build.rs owns architecture linker scripts and linker settings.
    fs::write(
        output.join("build-command.txt"),
        format!("case={case:?}\n{cmd:?}\n"),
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
    if matches!(case,ImageCase::MesaNvidia|ImageCase::VkQuake) || (case==ImageCase::BrowserNvidia && env::var("ALUMINOS_MESA_BUILD").as_deref()==Ok("1")) {
        checked(Command::new("python3").arg(root.join("toolchains/mesa/check_dispatch.py")).arg(&kernel))?;
    }
    if matches!(case,ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4|ImageCase::MesaNvidia|ImageCase::VkQuake) {
        let retained = invocation.join("cxx-kernel.elf");
        fs::copy(&kernel, &retained)?;
        let mut permissions = fs::metadata(&retained)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&retained, permissions)?;
    }
    if case.is_browser() {
        let retained = invocation.join("browser-kernel.elf");
        fs::copy(&kernel, &retained)?;
        let mut permissions = fs::metadata(&retained)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&retained, permissions)?;
        let hashes = Command::new("sha256sum").arg(&retained).output()?;
        if !hashes.status.success() { return Err("browser kernel hashing failed".into()); }
        fs::write(invocation.join("browser-kernel.sha256"), hashes.stdout)?;
        copy_browser_resources(inputs, &fat)?;
    }
    fs::copy(&kernel, fat.join("kernel"))?;
    fs::copy(&efi, fat.join("EFI/BOOT").join(efi.file_name().unwrap()))?;
    fs::write(fat.join("limine.conf"), limine_config(arch, case))?;
    fs::write(fat.join("launch-contract"), if env::var("ALUMINOS_X86_WALL_CLOCK").as_deref()==Ok(xtask::x86_wall_clock::SELECTOR) {
        xtask::x86_wall_clock::CONTRACT
    } else if env::var("ALUMINOS_LOCAL_DESKTOP").as_deref()==Ok("1") {
        include_bytes!("../../board/qemu-q35/local-desktop-launch-contract.txt").as_slice()
    } else if case.uses_network() { xtask::launch::network_contract_for_case(arch, case) } else { xtask::launch::contract_for_case(arch, case) })?;
    if case.uses_network() {
        let fixture = output.join("https");
        xtask::network::prepare(&fixture)?;
        xtask::network::write_modules(&fixture, &fat)?;
        for (name, _) in xtask::network::MODULES {
            let path = fat.join(name);
            let mut permissions = fs::metadata(&path)?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(path, permissions)?;
        }
    }
    // These paths belong to this invocation only; never modify a boot image.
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
// This hash belongs to the reviewed frozen browser closure, never a caller path.
fn browser_resource_hash(inputs: &Path) -> Result<String> {
    let frozen=inputs.join("browser-inputs");
    if !frozen.join("current-engine-count.txt").exists() {return Err("current browser input marker required".into());}
    let manifest:serde_json::Value=serde_json::from_slice(&fs::read(frozen.join("inputs-manifest.json"))?)?;
    if manifest["entry"].as_str()!=Some("browser") {return Err("current browser requires browser entry".into());}
    Ok(manifest["resources"]["sha256"].as_str().ok_or("missing current resource digest")?.to_owned())
}
fn copy_browser_resources(inputs: &Path, fat: &Path) -> Result<()> {
    let source = inputs.join("browser-inputs/resources.tar");
    let metadata = fs::symlink_metadata(&source)?;
    if !metadata.file_type().is_file() || !metadata.permissions().readonly() {
        return Err("browser resources must be a frozen read-only regular file".into());
    }
    let hash = browser_resource_hash(inputs)?;
    verify(&source, &hash)?;
    let destination = fat.join("browser-resources.tar");
    fs::copy(&source, &destination)?;
    verify(&destination, &hash)?;
    let mut permissions = fs::metadata(&destination)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&destination, permissions)?;
    Ok(())
}
fn verify_closed_fat(fat: &Path, expected: &[PathBuf]) -> Result<()> {
    fn walk(directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() { walk(&entry.path(), files)?; }
            else if kind.is_file() { files.push(entry.path()); }
            else { return Err("non-regular FAT input".into()); }
        }
        Ok(())
    }
    let mut actual = Vec::new();
    walk(fat, &mut actual)?;
    let mut expected = expected.to_vec();
    actual.sort(); expected.sort();
    if actual != expected { return Err("unexpected FAT file set".into()); }
    Ok(())
}
fn limine_config(arch: Arch, case: ImageCase) -> String {
    let contract=if case.uses_network() {xtask::launch::network_contract_for_case(arch,case)}
        else {xtask::launch::contract_for_case(arch,case)};
    let version=(1..=6).find(|version|contract.starts_with(format!("AluminOS trusted launch v{version}\n").as_bytes()))
        .expect("supported launch contract version");
    let mut config = format!("timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n    module_path: boot():/launch-contract\n    module_string: aluminos-launch-v{version}\n");
    if case.uses_network() {
        for (name, marker) in xtask::network::MODULES {
            config.push_str(&format!("    module_path: boot():/{name}\n    module_string: {marker}\n"));
        }
    }
    if case.is_browser() {
        config.push_str("    module_path: boot():/browser-resources.tar\n    module_string: aluminos-browser-resources-v1\n");
    }
    if case.uses_display() {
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
    if matches!(case, ImageCase::Memory(_) | ImageCase::MemoryPost) {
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
        if let ImageCase::Memory(memory) = case { classify_memory_probe(arch, memory, serial)?; }
        else { xtask::memory_probe::classify_memory_post(arch, serial)?; }
    }
    if case==ImageCase::SmpDeadlines {xtask::smp::validate_deadlines(serial,xtask::launch::topology_cpus()?)?;}
    else if case==ImageCase::SmpRuntime {xtask::smp::validate_runtime_retirement(serial,if arch==Arch::X86_64{4}else{xtask::launch::topology_cpus()?})?; if arch==Arch::X86_64 {xtask::smp::validate_x86_reservation(serial)?;}}
    else if case==ImageCase::SmpTopology {xtask::smp::validate_topology(serial,xtask::launch::topology_cpus()?)?;}
    else if case.is_smp() && !matches!(case,ImageCase::BrowserSmp|ImageCase::Ext4Namespace) { if arch==Arch::X86_64 {xtask::smp::validate_x86_tlb(serial)?;}else{xtask::smp::validate(serial)?;} }
    if case == ImageCase::SmpMemory { if arch==Arch::X86_64 {xtask::smp::validate_x86_memory(serial)?;}else{xtask::smp::validate_memory(serial)?;} }
    if case == ImageCase::SmpScheduler { if arch==Arch::X86_64{xtask::smp::validate_x86_scheduler(serial)?;}else{xtask::smp::validate_scheduler(serial)?;} }
    if case == ImageCase::SmpHost { xtask::smp::validate_host(serial)?; }
    if case == ImageCase::SmpPersonality { xtask::smp::validate_personality(serial)?; }
    Ok(actual)
}

// Shared by preflight and launch: never guess a different executable on failure.
fn standard_x86_qemu(case: ImageCase, mut lookup: impl FnMut(&str)->Option<PathBuf>) -> Result<(PathBuf,PathBuf,&'static str)> {
    let (variable, default, pin) = if case.uses_smp_qemu() {
        ("QEMU_SMP_ROOT", "qemu-tsc-deadline-smp", "qemu_smp_binary")
    } else if case.uses_network() {
        ("QEMU_NETWORK_ROOT", "qemu-tsc-deadline-net-header", "qemu_network_binary")
    } else {
        ("QEMU_DEADLINE_ROOT", "qemu-tsc-deadline-invtsc", "qemu_deadline_binary")
    };
    let installation = lookup(variable).or_else(|| lookup("HOME").map(|home|home.join(default)))
        .ok_or("QEMU installation requires an explicit root or HOME")?;
    Ok((installation.join("build/qemu-system-x86_64"),installation.join("src/qemu-8.2.2/pc-bios"),pin))
}
fn current_browser_preflight(root: &Path, case: ImageCase) -> Result<()> {
    let (binary,roms,binary_pin)=standard_x86_qemu(case,|key|env::var_os(key).map(PathBuf::from))?;
    let cache=root.join("target/xtask/vm-inputs");
    xtask::vm_inputs::prepare(&cache,&binary,pin(binary_pin),"qemu-system-x86_64")
        .map_err(|error|format!("browser QEMU preflight failed before build: {}: {error}; this CPU profile uses the pinned Spark TCG installation; use --runner spark-2, not the Mind VFIO bundle",binary.display()))?;
    xtask::vm_inputs::prepare_roms(&cache,&roms,pin("qemu_deadline_rom_manifest"))
        .map_err(|error|format!("browser QEMU ROM preflight failed before build: {}: {error}",roms.display()))?;
    println!("Browser QEMU preflight: executable and ROM pins verified ({})",binary.display());
    Ok(())
}

// Git commands run in fresh guests against one exclusively created disposable
// volume. A failed stage stops the sequence and retains that disk as evidence.
fn boot(root:&Path,invocation:&Path,inputs:&Path,arch:Arch,fat:&Path,case:ImageCase,timeout:Duration)->Result<()> {
    if case==ImageCase::Ext4Namespace{
        xtask::block::authenticate_sources_for_arch(root,arch)?;
        let mut disk=xtask::block::TestDisk::create_ext4_namespace(fat.parent().ok_or("namespace disk directory")?)?;
        let boot_disk=xtask::boot_disk::BootDisk::create(root,invocation,fat,disk.path(),arch)?;
        for persisted in [false,true] {
            boot_once(root,invocation,inputs,arch,fat,case,timeout,Some(&mut disk),Some((&boot_disk,persisted)))?;
        }
        return Ok(())
    }
    if case==ImageCase::BrowserExt4{
        xtask::block::authenticate_sources_for_arch(root,arch)?;
        let mut disk=xtask::block::TestDisk::create_browser(fat.parent().ok_or("browser disk directory")?,&fat.join("browser-resources.tar"),&browser_resource_hash(inputs)?)?;
        for step in 0..2{
            disk.prepare_browser_step(step)?;
            boot_once(root,invocation,inputs,arch,fat,case,timeout,Some(&mut disk),None)?;
            disk.retain_browser_step()?;
        }
        return Ok(())
    }
    if case==ImageCase::ProfileExt4{
        xtask::block::authenticate_sources_for_arch(root,arch)?;
        let mut disk=xtask::block::TestDisk::create_ext4_program(fat.parent().ok_or("profile disk directory")?)?;
        for step in 0..2{
            disk.prepare_profile_step(step)?;
            boot_once(root,invocation,inputs,arch,fat,case,timeout,Some(&mut disk),None)?;
            disk.retain_profile_step()?;
        }
        return Ok(())
    }
    if case==ImageCase::CxxExt4{
        xtask::block::authenticate_sources_for_arch(root,arch)?;
        let mut disk=xtask::block::TestDisk::create_ext4_program(fat.parent().ok_or("SQLite disk directory")?)?;
        for step in 0..3{
            disk.prepare_sqlite_step(step)?;
            boot_once(root,invocation,inputs,arch,fat,case,timeout,Some(&mut disk),None)?;
            disk.retain_sqlite_step()?;
        }
        return Ok(())
    }
    if case!=ImageCase::GitExt4{return boot_once(root,invocation,inputs,arch,fat,case,timeout,None,None)}
    xtask::block::authenticate_sources_for_arch(root,arch)?;
    let mut disk=xtask::block::TestDisk::create_ext4_program_kind(fat.parent().ok_or("Git disk directory")?,true)?;
    for step in 0..7 {
        disk.prepare_git_step(step)?;
        boot_once(root,invocation,inputs,arch,fat,case,timeout,Some(&mut disk),None)?;
        disk.retain_git_step()?;
    }
    Ok(())
}

fn boot_once(
    root: &Path,
    invocation: &Path,
    inputs: &Path,
    arch: Arch,
    fat: &Path,
    case: ImageCase,
    timeout: Duration,
    supplied_disk: Option<&mut xtask::block::TestDisk>,
    supplied_boot: Option<(&xtask::boot_disk::BootDisk,bool)>,
) -> Result<()> {
    let negative=arch==Arch::X86_64 && case==ImageCase::SmpMemory
        && std::env::var("ALUMINOS_X86_SMP_NEGATIVE").ok().as_deref()==Some("1");
    let expected = if negative{xtask::Verdict::Fail}else{case.expected()};
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let logs = invocation.join(format!(
        "{}-{}-{stamp}-{}",
        arch.name(),
        case.id(),
        std::process::id()
    ));
    fs::create_dir_all(&logs)?;
    let mut timings = xtask::timing::Timings::new(&logs.join("timings.json"));
    let outcome: Result<()> = (|| {
    eprintln!("Boot evidence: {}", logs.display());
    for name in ["source-manifest.json", "provenance.txt"] {
        fs::copy(invocation.join(name), logs.join(name))?;
    }
    let case_provenance = format!(
        "case={case:?}\nfeature={:?}\nexpected={expected:?}\nnegative-shootdown={negative}\n",
        image_feature(arch,case)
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
    let arm_firmware = root.join("toolchains/firmware/arm/evidence/artifacts");
    let arm_code = arm_firmware.join("AAVMF_CODE.no-net.fd");
    let arm_vars = arm_firmware.join("AAVMF_VARS.no-net.fd");
    let (default_code, vars) = match arch {
        Arch::Aarch64 => (
            arm_code.as_path(),
            arm_vars.as_path(),
        ),
        Arch::X86_64 => (
            Path::new("/usr/share/OVMF/OVMF_CODE_4M.fd"),
            Path::new("/usr/share/OVMF/OVMF_VARS_4M.fd"),
        ),
    };
    let vm_cache = root.join("target/xtask/vm-inputs");
    let network_code = invocation.join("network-firmware.fd");
    let code_input = if case.uses_network() && arch == Arch::X86_64 { network_code.as_path() } else { default_code };
    let code_pin = if case.uses_network() && arch == Arch::X86_64 { pin("OVMF_CODE_4M.no-net.fd") }
        else if arch == Arch::Aarch64 { pin("AAVMF_CODE.no-net.fd") }
        else { pin("OVMF_CODE_4M.fd") };
    let vars_pin = if arch == Arch::Aarch64 { pin("AAVMF_VARS.no-net.fd") } else { pin("OVMF_VARS_4M.fd") };
    let code = xtask::vm_inputs::prepare(&vm_cache, code_input, code_pin, "CODE.fd")?;
    let vars_template = xtask::vm_inputs::prepare(&vm_cache, vars, vars_pin, "VARS.fd")?;
    fs::write(logs.join("firmware.sha256"), format!("{code_pin}  {}\n{vars_pin}  {}\n", code.display(), vars_template.display()))?;
    let vars_copy = logs.join("VARS.fd");
    fs::copy(&vars_template, &vars_copy)?;
    // The ARM template is part of the read-only source snapshot. Only this
    // invocation's disposable copy may be written by firmware.
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&vars_copy)?.permissions().mode();
        fs::set_permissions(&vars_copy, fs::Permissions::from_mode(mode | 0o200))?;
    }
    let mut fresh_disk=if case.is_block() && supplied_disk.is_none(){
        xtask::block::authenticate_sources_for_arch(root,arch)?;
        Some(if case==ImageCase::BrowserExt4{xtask::block::TestDisk::create_browser(fat.parent().ok_or("browser disk parent")?,&fat.join("browser-resources.tar"),&browser_resource_hash(inputs)?)?} else if matches!(case,ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4) {xtask::block::TestDisk::create_ext4_program_kind(fat.parent().ok_or("ext4 program disk parent")?,case==ImageCase::GitExt4)?} else if case==ImageCase::Ext4Namespace {xtask::block::TestDisk::create_ext4_namespace(fat.parent().ok_or("ext4 disk parent")?)?} else if case==ImageCase::Ext4Replay {xtask::block::TestDisk::create_ext4_recovery(fat.parent().ok_or("ext4 disk parent")?)?} else if case==ImageCase::Ext4Read {xtask::block::TestDisk::create_ext4(fat.parent().ok_or("ext4 disk parent")?)?} else {xtask::block::TestDisk::create(fat.parent().ok_or("block disk parent")?,case.block_read_only())?})
    }else{None};
    let mut block_disk=supplied_disk.or(fresh_disk.as_mut());
    if let Some(disk)=&block_disk {
        let hash=Command::new("sha256sum").arg(disk.path()).output()?;
        if !hash.status.success(){return Err("initial test disk hash failed".into());}
        fs::write(logs.join("block-before.sha256"),hash.stdout)?;
    }
    let mut args = qemu_args_for_case(arch, fat, &code, &vars_copy, case);
    let contract = if case.uses_network() {
        xtask::launch::validate_network_for_case(arch, case, &args)?;
        xtask::launch::network_contract_for_case(arch, case)
    } else {
        xtask::launch::validate_base_for_case(arch, case, &args)?;
        xtask::launch::contract_for_case(arch, case)
    };
    if fs::read(fat.join("launch-contract"))? != contract {
        return Err("launch module changed".into());
    }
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
        let (input, rom_input, binary_pin) = if case==ImageCase::Audio || case.uses_browser_audio() {
            let input=env::var_os("ALUMINOS_AUDIO_QEMU").map(PathBuf::from).ok_or("x86 audio requires explicit pinned ALUMINOS_AUDIO_QEMU")?;
            let roms=env::var_os("ALUMINOS_AUDIO_QEMU_ROMS").map(PathBuf::from).ok_or("x86 audio requires explicit ALUMINOS_AUDIO_QEMU_ROMS")?;
            if !input.is_absolute() || !roms.is_absolute() || roms.is_symlink() || !roms.is_dir() || fs::canonicalize(&roms)?!=roms {
                return Err("x86 audio executable/ROM inputs must be absolute canonical paths".into());
            }
            let slirp=env::var_os("ALUMINOS_AUDIO_SLIRP").map(PathBuf::from).ok_or("x86 audio requires explicit copied ALUMINOS_AUDIO_SLIRP")?;
            fs::write(logs.join("libslirp.sha256"),verify(&slirp,pin("qemu_arm_network_slirp"))?)?;
            (input,roms,"qemu_x86_audio_binary")
        } else {
            standard_x86_qemu(case, |key| env::var_os(key).map(PathBuf::from))?
        };
        let binary = xtask::vm_inputs::prepare(&vm_cache, &input, pin(binary_pin), "qemu-system-x86_64")?;
        fs::write(logs.join("qemu-binary.sha256"), format!("{}  {}\n", pin(binary_pin), binary.display()))?;
        let (roms, manifest) = xtask::vm_inputs::prepare_roms(&vm_cache, &rom_input, pin("qemu_deadline_rom_manifest"))?;
        fs::copy(&manifest, logs.join("qemu-roms.json"))?;
        fs::write(logs.join("qemu-roms.sha256"), format!("{}  {}\n", pin("qemu_deadline_rom_manifest"), manifest.display()))?;
        args.extend(["-L".into(), roms.to_string_lossy().into_owned()]);
        binary
    } else {
        let (input, binary_pin) = if case.uses_browser_audio() {
            let slirp=env::var_os("ALUMINOS_AUDIO_SLIRP").map(PathBuf::from).ok_or("audio browser requires explicit copied ALUMINOS_AUDIO_SLIRP")?;
            fs::write(logs.join("libslirp.sha256"),verify(&slirp,pin("qemu_arm_network_slirp"))?)?;
            (env::var_os("ALUMINOS_AUDIO_QEMU").map(PathBuf::from).ok_or("browser audio requires pinned network-capable ALUMINOS_AUDIO_QEMU")?,"qemu_arm_browser_audio_binary")
        } else if case==ImageCase::Audio {
            (env::var_os("ALUMINOS_AUDIO_QEMU").map(PathBuf::from)
                .ok_or("audio requires ALUMINOS_AUDIO_QEMU pinned private binary")?, "qemu_arm_audio_binary")
        } else if case.uses_network() {
            fs::write(logs.join("libslirp.sha256"), verify(
                Path::new("/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/libslirp.so.0.4.0"),
                pin("qemu_arm_network_slirp"))?)?;
            (env::var_os("QEMU_ARM_NETWORK_BINARY").map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/home/crab/qemu-arm-net/build/qemu-system-aarch64")), "qemu_arm_network_binary")
        } else { (PathBuf::from("/usr/bin/qemu-system-aarch64"), "qemu_arm_binary") };
        let binary = xtask::vm_inputs::prepare(&vm_cache, &input, pin(binary_pin), "qemu-system-aarch64")?;
        fs::write(logs.join("qemu-binary.sha256"), format!("{}  {}\n", pin(binary_pin), binary.display()))?;
        // QEMU adds -L before its compiled default paths; it does not replace
        // them. ramfb requests this one legacy VGA ROM through fw_cfg. Freeze
        // it in the first directory and use a fresh CWD below so neither the
        // relative-name lookup nor a default directory supplies its bytes.
        let rom = xtask::vm_inputs::prepare(&vm_cache,
            &root.join("toolchains/firmware/arm/qemu-evidence/vgabios-ramfb.bin"), pin("qemu_arm_ramfb_rom"), "vgabios-ramfb.bin")?;
        let roms = rom.parent().ok_or("ROM directory")?;
        fs::write(logs.join("qemu-roms.sha256"), format!("{}  {}\n", pin("qemu_arm_ramfb_rom"), rom.display()))?;
        args.extend(["-L".into(), roms.to_string_lossy().into_owned()]);
        binary
    };
    let mut https_fixture = if case.uses_network() && (!case.is_runtime_benchmark() || matches!(case, ImageCase::SmpForeign | ImageCase::SmpBrowserOwner | ImageCase::SmpHttpStress)) {
        let directory = logs.join("https");
        fs::create_dir(&directory)?;
        for name in ["server.pem", "server.key", "https-nonce", "ca.pem", "https-root.der"] {
            fs::copy(fat.parent().unwrap().join("https").join(name), directory.join(name))?;
        }
        if case==ImageCase::BrowserExt4{
            fs::write(directory.join("ext4-profile-phase"),block_disk.as_ref().and_then(|disk|disk.browser_phase()).ok_or("missing browser phase")?)?;
        }
        Some(if case.is_speedometer() {
            xtask::network::Fixture::start_speedometer(&root.join("toolchains/speedometer-2.0/server.py"), &directory)?
        } else if case == ImageCase::SmpForeign { xtask::network::Fixture::start_worker(&directory)? }
        else if case == ImageCase::SmpHttpStress { xtask::network::Fixture::start_stress(&directory)? }
        else if case==ImageCase::BrowserDesktopMedia {xtask::network::Fixture::start_desktop_media(&directory,xtask::desktop_media::ORIGIN)?}
        else if case==ImageCase::BrowserVideo {xtask::network::Fixture::start_video(&directory)?}
        else if case==ImageCase::BrowserAudio {xtask::network::Fixture::start_audio(&directory)?}
        else if case.is_browser() { xtask::network::Fixture::start_browser(&directory)? }
        else { xtask::network::Fixture::start(&directory)? })
    } else { None };
    if case.is_runtime_benchmark() && !matches!(case, ImageCase::SmpForeign | ImageCase::SmpBrowserOwner | ImageCase::SmpHttpStress) {
        fs::create_dir(logs.join("https"))?;
        for name in ["server.pem", "server.key", "https-nonce", "ca.pem", "https-root.der"] {
            fs::copy(fat.parent().unwrap().join("https").join(name), logs.join("https").join(name))?;
        }
    }
    let clock_window = if case.uses_network() {
        let dates = xtask::network::certificate_dates(&logs.join("https"))?;
        Some(if case.is_browser() {xtask::network::ClockWindow::stamp_browser(dates)?}else{xtask::network::ClockWindow::stamp(dates)?})
    } else { None };
    if let Some(clock) = &clock_window {
        // Certificates already exist and compilation is complete. Refresh this
        // scalar directly before the closed image hash, never before compilation.
        let time = fat.join("boot-time");
        fs::remove_file(&time)?;
        let seconds = clock.seconds();
        fs::write(&time, seconds.to_le_bytes())?;
        let mut permissions = fs::metadata(&time)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&time, permissions)?;
        clock.check(&logs.join("clock-provenance.txt"), "stamp")?;
        if arch == Arch::X86_64 {
            fs::copy(invocation.join("network-firmware.sha256"), logs.join("network-firmware-input.sha256"))?;
        } else {
            fs::copy(logs.join("firmware.sha256"), logs.join("network-firmware-input.sha256"))?;
        }
    }
    let fresh_boot=if matches!(case,ImageCase::BrowserExt4|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4) {
        Some(xtask::boot_disk::BootDisk::create(root,&logs,fat,block_disk.as_ref().ok_or("missing GPT root")?.path(),arch)?)
    }else{None};
    let boot_disk=supplied_boot.map(|(disk,_)|disk).or(fresh_boot.as_ref());
    if let Some(disk)=boot_disk {
        let volume=block_disk.as_ref().ok_or("missing GPT root volume")?.path();
        args=disk.arguments(arch,fat,volume,&args)?;
    }
    let mut cmd = Command::new(&binary);
    if case.uses_browser_audio() || (arch==Arch::X86_64 && case==ImageCase::Audio) {
        let slirp=PathBuf::from(env::var_os("ALUMINOS_AUDIO_SLIRP").ok_or("audio slirp path")?);
        cmd.env("LD_LIBRARY_PATH",slirp.parent().ok_or("audio slirp parent")?);
    }
    if arch == Arch::Aarch64 { cmd.current_dir(&logs); }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(fs::File::create(logs.join("serial.log"))?)
        .stderr(fs::File::create(logs.join("qemu.stderr.log"))?);
    fs::write(logs.join("command.txt"), format!("{cmd:?}\n"))?;
    let mut version_command=Command::new(&binary);
    if case.uses_browser_audio() {version_command.env("LD_LIBRARY_PATH",PathBuf::from(env::var_os("ALUMINOS_AUDIO_SLIRP").ok_or("audio slirp path")?).parent().ok_or("audio slirp parent")?);}
    let version = version_command.arg("--version").output()?;
    fs::write(logs.join("qemu-version.txt"), version.stdout)?;
    let mut image_files = vec![fat.join("kernel"), fat.join("limine.conf"), fat.join("launch-contract")];
    image_files.push(fat.join("EFI/BOOT").join(if arch == Arch::X86_64 { "BOOTX64.EFI" } else { "BOOTAA64.EFI" }));
    if case.uses_network() {
        image_files.extend(xtask::network::MODULES.map(|(name, _)| fat.join(name)));
    }
    if case.is_browser() {
        verify(&fat.join("browser-resources.tar"), &browser_resource_hash(inputs)?)?;
        image_files.push(fat.join("browser-resources.tar"));
    }
    verify_closed_fat(fat, &image_files)?;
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
    if let Some(clock) = &clock_window {
        clock.check(&logs.join("clock-prelaunch.txt"), "before-spawn")?;
    }
    timings.finish("prepare-vm")?;
    let outcome = if case == ImageCase::SmpForeign {
        xtask::qmp::run_worker_network_qmp(&mut cmd, timeout, &logs.join("qmp.jsonl"),
            &logs.join("serial.log"), &logs.join("input-baseline.ppm"), &logs.join("display.ppm"))
            .map(|(c,l,d,i)| (c,l,d,i,xtask::text::TextEvidence::default()))
    } else if case==ImageCase::PrimaryIdle || case.is_runtime_benchmark() {
        xtask::qmp::run_qmp(&mut cmd, timeout, &logs.join("qmp.jsonl"))
            .map(|(c,l)| (c,l,xtask::display::DisplayEvidence::default(),xtask::input::InputEvidence::default(),xtask::text::TextEvidence::default()))
    } else if case.is_diagnostic_browser() {
        let diagnostic = if case==ImageCase::BrowserDesktopMedia {xtask::qmp::run_browser_desktop_media_qmp} else if matches!(case,ImageCase::BrowserAudio|ImageCase::BrowserVideo) {xtask::qmp::run_browser_audio_qmp} else if case.is_speedometer() { xtask::qmp::run_browser_speedometer_qmp } else { xtask::qmp::run_browser_google_qmp };
        diagnostic(&mut cmd,timeout,&logs.join("qmp.jsonl"),
            &logs.join("serial.log"),&logs.join("display.ppm"))
            .map(|(c,l,d,t)|(c,l,d,t.input,t))
    } else if case.is_browser() {
        xtask::qmp::run_browser_qmp(arch,&mut cmd,timeout,&logs.join("qmp.jsonl"),
            &logs.join("serial.log"),&logs.join("browser-baseline.ppm"),&logs.join("browser-preedit.ppm"),&logs.join("display.ppm"))
            .map(|(c,l,d,t)|(c,l,d,t.input,t))
    } else if case == ImageCase::Text {
        xtask::qmp::run_text_qmp(arch, &mut cmd, timeout, &logs.join("qmp.jsonl"),
            &logs.join("serial.log"), &logs.join("text-baseline.ppm"), &logs.join("text-preedit.ppm"), &logs.join("display.ppm"))
            .map(|(c,l,d,t)| (c,l,d,t.input,t))
    } else if case == ImageCase::Input {
        xtask::qmp::run_input_qmp(arch, &mut cmd, timeout, &logs.join("qmp.jsonl"),
            &logs.join("serial.log"), &logs.join("input-baseline.ppm"), &logs.join("display.ppm"))
            .map(|(c,l,d,i)| (c,l,d,i,xtask::text::TextEvidence::default()))
    } else if case.uses_display() {
        xtask::qmp::run_display_qmp(
            &mut cmd,
            timeout,
            &logs.join("qmp.jsonl"),
            &logs.join("serial.log"),
            &logs.join("display.ppm"),
        ).map(|(completion,lifecycle,evidence)| (completion,lifecycle,evidence,xtask::input::InputEvidence::default(),xtask::text::TextEvidence::default()))
    } else {
        xtask::qmp::run_qmp(&mut cmd, timeout, &logs.join("qmp.jsonl")).map(
            |(completion, lifecycle)| {
                (
                    completion,
                    lifecycle,
                    xtask::display::DisplayEvidence::default(),
                    xtask::input::InputEvidence::default(),
                    xtask::text::TextEvidence::default(),
                )
            },
        )
    };
    if case.is_speedometer() && logs.join("speedometer-result.json").is_file() {
        let hashes = Command::new("sha256sum").current_dir(&logs).arg("speedometer-result.json").output()?;
        if !hashes.status.success() { return Err("Speedometer result hashing failed".into()); }
        fs::write(logs.join("speedometer-result.sha256"), hashes.stdout)?;
    }
    timings.finish("guest")?;
    let (completion, lifecycle, display_evidence, input_evidence, text_evidence) = match outcome {
        Ok(result) => result,
        Err(error) => {
            if case.is_diagnostic_browser() {
                fs::write(logs.join("diagnostic-outcome.txt"), if case.is_speedometer() && logs.join("speedometer-result.json").is_file() {
                    "unverified\nNative Speedometer result JSON retained and hashed; QMP/process diagnostic failed before final rendering review.\n"
                } else { "unverified\nQMP/process diagnostic failed before verification.\n" })?;
            }
            fs::write(
                logs.join("result.txt"),
                format!("case={case:?}\nexpected={expected:?}\nQMP/process error: {error}\n"),
            )?;
            return Err(error.into());
        }
    };
    let serial = fs::read_to_string(logs.join("serial.log"))?;
    let mut verdict = if negative {
        classify(arch,completion.status.code(),&serial,completion.timed_out,&lifecycle)
            .and_then(|v|xtask::smp::validate_x86_negative(&serial).map(|()|v))
    } else if case == ImageCase::SmpForeign {
        xtask::input::classify_input(arch, completion.status.code(), &serial, completion.timed_out,
            &lifecycle, &display_evidence, &input_evidence)
            .and_then(|v| xtask::smp::validate_foreign(&serial).map(|()| v))
    } else if case.is_runtime_benchmark() {
        classify(arch, completion.status.code(), &serial, completion.timed_out, &lifecycle)
            .and_then(|v| (if case == ImageCase::SmpHttpStress { xtask::smp::validate_http_stress(&serial) } else if case == ImageCase::SmpBrowserOwner { xtask::smp::validate_browser_owner(&serial) } else if case == ImageCase::SmpForeign { xtask::smp::validate_foreign(&serial) } else if case == ImageCase::OwnerLedger { xtask::owner_ledger::validate(&serial) } else if case == ImageCase::MemoryCompare { xtask::memory_compare::validate(&serial) } else { xtask::mapping_benchmark::validate(&serial) }).map(|()| v))
    } else if case.is_diagnostic_browser() {
        if case==ImageCase::BrowserExt4 {xtask::browser::classify_ext4_startup(completion.status.code(),&serial,completion.timed_out,&lifecycle,&display_evidence)}
        else if case==ImageCase::BrowserDesktopMedia {Err("combined desktop media requires physical app/media/video and close/reopen evidence; not yet verified".into())}
        else if case==ImageCase::BrowserVideo {Err("CPU presentation video requires independent motion/colour/frame and audio evidence; not yet verified".into())}
        else if case==ImageCase::BrowserAudio {xtask::browser::classify_audio(completion.status.code(),&serial,completion.timed_out,&lifecycle,&display_evidence)}
        else if case.is_speedometer() { xtask::browser::classify_speedometer_diagnostic(&serial) }
        else { xtask::browser::classify_google_diagnostic(&serial) }
    } else if case.is_browser() {
        if arch == Arch::Aarch64 {
            xtask::browser::classify_startup(completion.status.code(), &serial, completion.timed_out,
                &lifecycle, &display_evidence, &text_evidence)
        } else {
            xtask::browser::classify(arch,completion.status.code(),&serial,completion.timed_out,
                &lifecycle,&display_evidence,&text_evidence)
        }
    } else if case == ImageCase::Text {
        xtask::text::classify_text(arch, completion.status.code(), &serial, completion.timed_out,
            &lifecycle, &display_evidence, &text_evidence)
    } else if case == ImageCase::Input {
        xtask::input::classify_input(arch, completion.status.code(), &serial, completion.timed_out,
            &lifecycle, &display_evidence, &input_evidence)
    } else if case==ImageCase::PrimaryIdle {
        classify_image(arch,case,completion.status.code(),&serial,completion.timed_out,&lifecycle)
    } else if case.uses_display() {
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
    if case==ImageCase::BrowserSmp {verdict=verdict.and_then(|v|xtask::smp::validate_x86_browser(&serial).map(|()|v));}
    if let Some(fixture) = &mut https_fixture {
        if !case.is_diagnostic_browser() {
            let nonce = fs::read_to_string(fat.join("https-nonce"))?;
            let evidence = fixture.evidence()?;
            verdict = verdict.and_then(|v| {
                let transcript = fs::read_to_string(logs.join("qmp.jsonl")).map_err(|e| e.to_string())?;
                let result = if case == ImageCase::SmpForeign { xtask::network::verify_worker_qmp_clock(&transcript, &nonce) }
                    else if case.is_preserved_browser() && arch == Arch::X86_64 { xtask::browser::verify_qmp_clock(&transcript) }
                    else { xtask::network::verify_qmp_clock(&transcript) };
                result.map(|()| v)
            });
            verdict = verdict.and_then(|v| {
                let result=if case==ImageCase::SmpForeign {xtask::network::verify_worker_https(&serial,&evidence,&nonce)}
                    else if case==ImageCase::SmpHttpStress {xtask::network::verify_stress_https(&serial,&evidence,&nonce)}
                    else if case==ImageCase::SmpBrowserOwner {xtask::network::verify_owner_https(&serial,&evidence,&nonce)}
                    else if case.is_preserved_browser() && arch==Arch::Aarch64 {xtask::browser::verify_startup_https(&serial,&evidence,&nonce)}
                    else if case.is_preserved_browser() {xtask::browser::verify_https(&serial,&evidence,&nonce)}
                    else {xtask::network::verify_https(&serial,&evidence,&nonce)};
                result.map(|()|v)
            });
        }
    }
    drop(https_fixture);
    if matches!(case,ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4|ImageCase::MesaNvidia|ImageCase::VkQuake) {
        let mut parser = Command::new("python3");
        parser.arg(root.join("scripts/test-cxx.py")).arg(logs.join("serial.log"));
        if env::var("ALUMINOS_MESA_BUILD").as_deref() == Ok("1") { parser.arg("--mesa"); }
        let result = parser.output()?;
        fs::write(logs.join("cxx-parser.stdout"), &result.stdout)?;
        fs::write(logs.join("cxx-parser.stderr"), &result.stderr)?;
        if !result.status.success() { verdict = Err("invalid native CXX evidence; see cxx-parser.stderr".into()); }
    }
    if case.uses_display() && logs.join("display.ppm").is_file() {
        let hashes = Command::new("sha256sum")
            .current_dir(&logs)
            .arg("display.ppm")
            .output()?;
        if !hashes.status.success() {
            return Err("screenshot hashing failed".into());
        }
        fs::write(logs.join("display.sha256"), hashes.stdout)?;
    }
    if case == ImageCase::Input && logs.join("input-baseline.ppm").is_file() {
        let hashes = Command::new("sha256sum").current_dir(&logs).arg("input-baseline.ppm").output()?;
        if !hashes.status.success() { return Err("baseline screenshot hashing failed".into()); }
        fs::write(logs.join("input-baseline.sha256"), hashes.stdout)?;
    }
    if matches!(case,ImageCase::Text|ImageCase::Browser|ImageCase::BrowserSmp) {
        let names=if case.is_preserved_browser() {["browser-baseline","browser-preedit"]} else {["text-baseline","text-preedit"]};
        for name in names {
            if logs.join(format!("{name}.ppm")).is_file() {
                let hashes = Command::new("sha256sum").current_dir(&logs).arg(format!("{name}.ppm")).output()?;
                if !hashes.status.success() { return Err("text screenshot hashing failed".into()); }
                fs::write(logs.join(format!("{name}.sha256")), hashes.stdout)?;
            }
        }
    }
    if xtask::browser::needs_diagnostic_notice(case) {
        let message = if case.is_speedometer() {
            if logs.join("speedometer-result.json").is_file() {
                "unverified\nNative Speedometer 2.0 result schema validated and original JSON retained; actual final rendering and benchmark acceptance require review.\n"
            } else { "unverified\nOfficial Speedometer completion/result has not been verified.\n" }
        } else if case==ImageCase::BrowserDesktopMedia {"unverified\nIntegrated desktop app/media/video and lifecycle acceptance remains pending.\n"}
        else if case==ImageCase::BrowserVideo {"unverified\nCPU video motion/colour/frame and audio evidence require independent review.\n"}
        else { "unverified\nGoogle search interaction has not been verified.\n" };
        fs::write(logs.join("diagnostic-outcome.txt"), message)?;
    }
    fs::write(
        logs.join("result.txt"),
        format!(
            "case={case:?}\nexpected={expected:?}\nexit={:?}\ntimeout={}\nlifecycle={lifecycle:?}\ndisplay={display_evidence:?}\ninput={input_evidence:?}\ntext={text_evidence:?}\nresult={verdict:?}\n",
            completion.status.code(),
            completion.timed_out
        ),
    )?;
    if case==ImageCase::BrowserAudio && verdict.is_ok() {
        if !xtask::browser::audio_ended_raster(&fs::read(logs.join("display.ppm"))?) {return Err("audio requires the actual rendered Ended state before quit".into());}
        let lifecycle=env::var("ALUMINOS_AUDIO_LIFECYCLE").as_deref()==Ok("1");
        if lifecycle {xtask::browser::classify_audio_lifecycle(&serial)?;}
        if env::var("ALUMINOS_AUDIO_TEARDOWN").as_deref()==Ok("1") {xtask::browser::classify_audio_teardown(&serial)?;}
        if env::var("ALUMINOS_AUDIO_CONTROL_TEST").as_deref()==Ok("1") {xtask::browser::classify_audio_discard_control(&serial)?;}
        let mut capture=Command::new("python3");capture.arg(root.join("scripts/test-browser-audio-capture.py"))
            .arg(fat.parent().unwrap().join("audio.wav"));
        if lifecycle {capture.arg("2");}
        checked(&mut capture)?;
    }
    if case==ImageCase::Audio && verdict.is_ok() {
        checked(Command::new("python3").arg(root.join("scripts/test-audio-capture.py"))
            .arg(fat.parent().unwrap().join("audio.wav")))?;
    }
    if case.is_block() && verdict.is_ok(){
        if matches!(case,ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4) {
            if case==ImageCase::ProfileExt4{
                let phase=match block_disk.as_ref().and_then(|disk|disk.profile_phase()){Some(0)=>"persisted",Some(1)=>"reopened",_=>return Err("missing profile phase".into())};
                let expected=format!("current-storage: cookies=verified local-storage=verified hsts=verified profile-isolation=verified origin-isolation=verified phase={phase}");
                if serial.lines().filter(|line|*line==expected).count()!=1{return Err("missing native storage profile verification".into())}
            }
            let metrics=xtask::block::program_metrics(&serial)?;
            fs::write(logs.join("ext4-workload.json"),serde_json::to_vec_pretty(&metrics)?)?;
        } else if case==ImageCase::BrowserExt4 {
            if !serial.contains("AluminOS: EXT4 browser root=mounted profile=/home/browser/profiles"){return Err("persistent browser root was not installed".into())}
            let phase=block_disk.as_ref().and_then(|disk|disk.browser_phase()).ok_or("missing browser phase")?;
            checked(Command::new("python3").arg(root.join("xtask/ext4_profile.py")).arg(&logs).arg(fs::read_to_string(fat.join("https-nonce"))?.trim()).arg(phase))?;
        } else if case==ImageCase::Ext4Namespace {xtask::block::classify_ext4_namespace_boot(&serial,supplied_boot.ok_or("missing namespace GPT disk")?.1)?;} else if case==ImageCase::Ext4Replay {xtask::block::classify_ext4_replay(&serial)?;} else if case==ImageCase::Ext4Read {xtask::block::classify_ext4(&serial)?;} else if let Some(fault)=case.block_fault(){xtask::block::classify_fault(&serial,fault)?;}else{xtask::block::classify(&serial,case.block_read_only())?;}
        let boot_check=Command::new("sha256sum").arg("--check").arg(logs.join("image.sha256")).current_dir(fat).output()?;
        fs::write(logs.join("block-boot-image-check.txt"),&boot_check.stdout)?;
        if !boot_check.status.success(){return Err("read-only firmware boot image changed".into());}
        if let Some(disk)=boot_disk {
            if case==ImageCase::Ext4Namespace && serial.lines().filter(|line|*line=="AluminOS: GPT root identity=verified copies=consistent scope=partition").count()!=1{return Err("missing GPT root admission".into())}
            let extracted=disk.extract(root,&logs)?;
            block_disk.as_mut().ok_or("missing root oracle")?.import_root(&extracted)?;
        }
        let checked=block_disk.as_mut().ok_or("missing owned test disk")?.verify()?;
        fs::write(logs.join("block-host-image.txt"),checked)?;
        if case==ImageCase::BrowserExt4{block_disk.as_ref().unwrap().verify_browser_profile(fs::read_to_string(fat.join("https-nonce"))?.trim())?;}
        let hash=Command::new("sha256sum").arg(block_disk.as_ref().unwrap().path()).output()?;
        if !hash.status.success(){return Err("final test disk hash failed".into());}
        fs::write(logs.join("block-after.sha256"),hash.stdout)?;
    }
    let actual = verdict.map_err(|e| format!("{e}; logs: {}", logs.display()))?;
    if actual != expected {
        return Err(format!(
            "expected {expected:?}, observed {actual:?}; logs: {}",
            logs.display()
        )
        .into());
    }
    let mut validation = Command::new("python3");
    validation.arg(root.join("xtask/verify_guest.py"))
        .arg(arch.name()).arg(case.id()).arg(logs.join("serial.log"));
    if case.is_browser() && !case.is_runtime_benchmark() { validation.arg("--browser"); }
    if !case.requires_takeover() { validation.arg("--no-takeover"); }
    if arch == Arch::X86_64 && case == ImageCase::BrowserSmp { validation.arg("--smp-browser"); }
    checked(&mut validation)?;
    if let Some(clock) = &clock_window {
        if let Err(error) = clock.check(&logs.join("clock-finish.txt"), "after-complete-evidence") {
            fs::write(logs.join("result.txt"), format!("case={case:?}\nresult=Err({error})\n"))?;
            return Err(error.into());
        }
    }
    timings.finish("verify")?;
    println!(
        "{} {} {expected:?}: verified serial and case-specific evidence; {}",
        arch.name(),
        case.id(),
        logs.display()
    );
    Ok(())
    })();
    fs::write(logs.join("outcome.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "version": 1, "arch": arch.name(), "case": case.id(),
        "expected": format!("{expected:?}"), "success": outcome.is_ok(),
        "covered_cases": if case == ImageCase::MemoryPost { xtask::MemoryCase::POST.iter().map(|case| case.id()).collect::<Vec<_>>() } else { vec![case.id()] },
        "error": outcome.as_ref().err().map(|error| error.to_string()),
    }))?)?;
    outcome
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
                "ALUMINOS_TOPOLOGY_CPUS",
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
// The explicit Browser command checks its affected host contract and policy.
// It does not rebuild the historical dual-target suite during x86-only work.
fn browser_host_checks(root:&Path)->Result<()> {
    derp_host_checks(root)?;
    presentation_handoff_checks(root)?;
    checked(Command::new("cargo").args(["test", "--manifest-path", "tests/browser-chrome/Cargo.toml", "--target-dir"])
        .arg(root.join("target/browser-chrome")).current_dir(root))?;
    checked(Command::new("cargo").args(["test", "--manifest-path", "tests/browser-interaction/Cargo.toml", "--target-dir"])
        .arg(root.join("target/browser-interaction")).current_dir(root))?;
    checked(Command::new("cargo").args(["test", "--manifest-path", "tests/browser-input/Cargo.toml", "--target-dir"])
        .arg(root.join("target/browser-input")).current_dir(root))?;
    checked(Command::new("python3").arg(root.join("tests/browser-harness/test_contract.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_remote_display.py")))?;
    checked(Command::new("cargo").args(["test","--locked","-p","xtask","--test","browser","--lib","--bin","xtask"]).current_dir(root))?;
    checked(Command::new("python3").arg(root.join("tests/browser-page/test_fixture.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_navigation_fixture.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/board-network-clock/test_clock.py")))?;
    if std::env::consts::ARCH == "x86_64" {
        checked(Command::new("python3").arg("-B").arg(root.join("tests/desktop-ux/test_x86.py")))?;
    }
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-layout")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-workspace")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-navigation")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-inflight")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-replay")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/x86-platform/test_input_reports.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/x86-platform/test_memcpy.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/browser-input/test_diagnostics.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/browser-activation/test_runtime_capacity.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/browser-activation/test_http_policy.py")))?;
    architecture_check(root)
}
// Explicit x86 input work verifies the affected scene/guest state and QMP pump.
// The default ALL suite retains its existing broader checks.
fn text_host_checks(root: &Path) -> Result<()> {
    checked(Command::new("cargo").args(["test", "--locked", "-p", "aluminos-text", "-p", "aluminos-interaction", "-p", "aluminos-font"]).current_dir(root))?;
    checked(Command::new("cargo").args(["test", "--manifest-path", "tests/text-guest/Cargo.toml", "--target-dir"])
        .arg(root.join("target/text-guest")).current_dir(root))?;
    checked(Command::new("cargo").args(["test", "--locked", "-p", "xtask", "--test", "text"]).current_dir(root))?;
    checked(Command::new("python3").arg(root.join("toolchains/fonts/cjk-bitmap.py")).arg(root.join("resources/fonts/cjk")).arg("--check"))?;
    architecture_check(root)
}
fn input_host_checks(root: &Path) -> Result<()> {
    checked(Command::new("cargo").args(["test", "--locked", "-p", "aluminos-desktop"]).current_dir(root))?;
    checked(Command::new("cargo").args(["test", "--locked", "-p", "xtask", "--test", "input"]).current_dir(root))?;
    architecture_check(root)
}
fn derp_host_checks(root: &Path) -> Result<()> {
    // These crates have independent workspaces, so the root package test list
    // cannot cover their shared-registry lifecycle and native close protocol.
    for (manifest, target) in [
        ("apps/derp/Cargo.toml", "target/derp"),
        ("personality/derp-desktop/Cargo.toml", "target/derp-boundary"),
    ] {
        checked(Command::new("cargo")
            .args(["test", "--manifest-path", manifest, "--target-dir"])
            .arg(root.join(target))
            .current_dir(root))?;
    }
    // The shell feature exercises the extracted production common admission
    // path, including shared remote/local IDs and allocation-before-effects.
    checked(Command::new("cargo")
        .args(["test", "--manifest-path", "tests/browser-services/Cargo.toml",
            "--features", "test-browser-shell", "--target-dir"])
        .arg(root.join("target/browser-services"))
        .current_dir(root))?;
    checked(Command::new("python3").arg("-B").arg(root.join("apps/derp/tests/native_open_binding_test.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("apps/derp/tests/native_bundle.py")))?;
    for script in ["native_host_inputs_test.py", "native_host_oracle_test.py", "native_file_gate_test.py", "native_files_qualify_test.py", "native_file_geometry_test.py", "native_file_host_inputs_test.py", "native_file_focus_test.py", "native_file_selection_test.py", "native_mutation_ready_test.py", "native_launch_test.py", "native_paste_upgrade_test.py"] {
        checked(Command::new("python3").arg("-B").arg(root.join("apps/derp/tests").join(script)))?;
    }
    Ok(())
}
fn presentation_handoff_checks(root: &Path) -> Result<()> {
    for script in ["test_workspace_pixels.py", "test_workspace_fault.py",
        "test_clock_evidence.py", "test_clock_observer.py"] {
        checked(Command::new("python3").arg("-B")
            .arg(root.join("tests/x86-platform").join(script)))?;
    }
    if cfg!(target_arch="x86_64") {
        checked(Command::new("python3").arg("-B")
            .arg(root.join("tests/x86-platform/test_clock_abi.py")))?;
    }
    clock_protocol_checks(root)
}
fn clock_protocol_checks(root:&Path)->Result<()> {
    let protocol = root.join("target/x86-clock-protocol-tests");
    checked(Command::new("rustup").args(["run", TOOLCHAIN, "rustc", "--edition=2024", "--test"])
        .arg(root.join("arch/x86_64/wall_clock.rs")).arg("-o").arg(&protocol))?;
    checked(&mut Command::new(&protocol))?;
    Ok(())
}
fn host_checks(root: &Path) -> Result<()> {
    // The metadata checks run offline, including features not built by xtask itself.
    checked(Command::new("rustup").args(["run", TOOLCHAIN, "cargo", "fetch", "--locked"]).current_dir(root))?;
    derp_host_checks(root)?;
    presentation_handoff_checks(root)?;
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
                "aluminos-desktop",
                "-p",
                "aluminos-display",
                "-p", "aluminos-audio",
                "-p", "aluminos-hda", "-p", "aluminos-block",
                "-p",
                "aluminos-pci",
                "-p",
                "aluminos-input",
                "-p",
                "aluminos-virtio",
                "-p",
                "aluminos-interaction",
                "-p", "aluminos-text",
                "-p", "aluminos-font",
                "-p", "aluminos-scheduler",
                "-p", "aluminos-network",
                "-p", "aluminos-tls",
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
        "test-replay-firmware.py",
        "test-gpu-mode-profile.py",
        "test-dma-namespace.py",
    ] {
        checked(Command::new("python3").arg(root.join("scripts").join(script)))?;
    }
    checked(Command::new("python3").arg(root.join("xtask/test_memory_takeover.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_https_fixture.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_desktop_client_gateway.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_navigation_fixture.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_audio_fixture.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_video_fixture.py")))?;
    checked(Command::new("python3").args(["-B"]).arg(root.join("toolchains/cxx/current/test_freeze.py")))?;
    checked(Command::new("python3").args(["-B"]).arg(root.join("toolchains/cxx/libc-rpmalloc/test_public_reserve_commit.py")))?;
    checked(Command::new("python3").args(["-B"]).arg(root.join("toolchains/cxx/libc-rpmalloc/test_public_runtime.py")))?;
    checked(Command::new("python3").args(["-B"]).arg(root.join("toolchains/cxx/cpu-video/test_fallback_reference.py")))?;
    checked(Command::new("python3").arg(root.join("tests/browser-page/test_fixture.py")))?;
    for script in ["tests/desktop-ux/test_display.py", "tests/desktop-ux/test_arm.py", "tests/desktop-ux/test_sampling.py",
        "tests/input-latency/test_compare_idle.py", "tests/input-latency/test_cpu_cost.py",
        "tests/desktop-media/test_primary_idle_handoff.py", "tests/desktop-ux/test_launcher_locator.py",
        "tests/desktop-ux/test_closed_frontend.py", "tests/desktop-ux/test_backend_schema.py",
        "tests/desktop-ux/test_clipboard_completion.py", "tests/desktop-ux/test_fixture_admission.py",
        "tests/desktop-ux/test_listing_ready.py", "tests/desktop-ux/test_listing_navigation.py",
        "tests/desktop-ux/test_strict_stop.py", "tests/desktop-ux/test_audio_prefix.py", "tests/desktop-ux/test_audio_baseline.py",
        "tests/desktop-ux/test_retirement.py",
        "tests/desktop-ux/test_topology.py", "tests/desktop-ux/test_deadline.py",
        "tests/desktop-ux/test_media_controls.py", "tests/desktop-ux/test_userflow.py",
        "tests/desktop-ux/test_stage_assets.py", "tests/desktop-ux/test_runtime_mount.py"] {
        checked(Command::new("python3").arg("-B").arg(root.join(script)))?;
    }
    if std::env::consts::ARCH == "x86_64" {
        checked(Command::new("python3").arg("-B").arg(root.join("tests/desktop-ux/test_x86.py")))?;
    }
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-layout")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-workspace")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-navigation")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-inflight")))?;
    checked(Command::new("python3").args(["-B","-m","unittest","discover","-s"]).arg(root.join("tests/shell-replay")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/x86-platform/test_input_reports.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/x86-platform/test_memcpy.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/browser-input/test_diagnostics.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/browser-activation/test_runtime_capacity.py")))?;
    checked(Command::new("python3").arg("-B").arg(root.join("tests/browser-activation/test_http_policy.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_snapshot.py")))?;
    checked(Command::new("python3").args(["-B", "-m", "unittest", "discover", "-s"]).arg(root.join("tests/build-pipeline")))?;
    checked(Command::new("python3").arg(root.join("apps/derp/tests/native_oracle_test.py")))?;
    checked(Command::new("python3").args(["-B"]).arg(root.join("xtask/test_native_worker_capability.py")))?;
    checked(Command::new("python3").arg(root.join("apps/derp/tests/scheduler_oracle_test.py")))?;
    for script in ["key_oracle_test.py", "image_oracle_test.py", "native_platform_test.py", "transfer_gate_test.py"] {
        checked(Command::new("python3").arg("-B").arg(root.join("apps/derp/tests").join(script)))?;
    }
    checked(Command::new("python3").arg("-B").arg(root.join("personality/browser-shell/test_compile_inputs.py")))?;
    for script in ["test_audio_oracle.py", "test_video_oracle.py", "test_handoff_oracle.py", "test_mode_oracle.py", "test_idle_oracle.py", "test_idle_diagnostic.py", "test_primary_idle.py", "test_legacy_idle.py", "test_primary_idle_composed.py", "test_network_error.py"] {
        checked(Command::new("python3").arg(root.join("tests/desktop-media").join(script)))?;
    }
    checked(Command::new("python3").arg(root.join("scripts/test-audio-capture-regression.py")))?;
    for script in ["test-freeze.py","test-compile.py","test-period.py","test-capture.py"] {
        checked(Command::new("python3").arg(root.join("personality/browser-audio").join(script)))?;
    }
    checked(Command::new("python3").arg(root.join("xtask/test_display.py")))?;
    checked(Command::new("python3").arg(root.join("xtask/test_remote_display.py")))?;
    checked(Command::new("python3").arg(root.join("scripts/test-threads.py")).arg("--fixtures"))?;
    checked(Command::new("python3").arg(root.join("scripts/test-cxx.py")).arg("--fixtures"))?;
    checked(Command::new("cargo").args(["test", "--manifest-path", "tests/text-guest/Cargo.toml"]).current_dir(root))?;
    for manifest in ["tests/boot-https/Cargo.toml", "tests/https-guest/Cargo.toml"] {
        checked(Command::new("cargo").args(["test", "--manifest-path", manifest]).current_dir(root))?;
    }
    architecture_check(root)
}
fn main() {
    if let Err(e) = run() {
        eprintln!("xtask: {e}");
        std::process::exit(1);
    }
}
// Normalize demo once, before runner checks or side effects. All subsequent
// build, host, guest, clock and teardown paths are exactly the test pipeline.
fn parse_options(mut args: impl Iterator<Item = String>) -> Result<(String, String, Duration, Option<ImageCase>)> {
    let action = args
        .next()
        .ok_or("usage: cargo xtask demo | build|run|test --target aarch64|x86_64|all [--timeout SECONDS] [--case CASE]")?;
    if action == "bench" {
        return Err(format!("{action} is not implemented").into());
    }
    if !["demo", "build", "run", "test", "host-test", "arch-check"].contains(&action.as_str()) {
        return Err(format!("unknown command {action}").into());
    }
    let demo = action == "demo";
    let mut target = if demo { "x86_64" } else { "all" }.to_owned();
    let mut timeout = Duration::from_secs(if demo { 440 } else { 120 });
    let mut selected_case = demo.then_some(ImageCase::Browser);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--target" => target = args.next().ok_or("missing --target value")?,
            "--case" => {
                let id = args.next().ok_or("missing --case value")?;
                selected_case = Some(
                    ImageCase::ALL
                        .into_iter()
                        .chain([ImageCase::BrowserExt4,ImageCase::ProfileExt4,ImageCase::CxxExt4,ImageCase::GitExt4,ImageCase::MesaNvidia,ImageCase::VkQuake,ImageCase::Nvidia,ImageCase::NvidiaRetained,ImageCase::BrowserNvidia,ImageCase::MemoryPost,ImageCase::PrimaryIdle,ImageCase::BlockShortUsed,ImageCase::BlockBadId,ImageCase::BlockTimeout,ImageCase::Ext4Namespace,ImageCase::Ext4Replay,ImageCase::Ext4Read,ImageCase::Block,ImageCase::BlockReadOnly,ImageCase::BrowserDesktopMedia,ImageCase::BrowserAudio,ImageCase::BrowserVideo,ImageCase::Audio, ImageCase::Smp, ImageCase::SmpTopology, ImageCase::SmpRuntime, ImageCase::SmpDeadlines, ImageCase::SmpMemory, ImageCase::SmpScheduler, ImageCase::SmpPersonality, ImageCase::SmpHost, ImageCase::SmpForeign, ImageCase::SmpBrowserOwner, ImageCase::SmpHttpStress, ImageCase::Browser, ImageCase::BrowserSmp, ImageCase::BrowserScanout, ImageCase::BrowserGpu, ImageCase::BrowserGpuSmp, ImageCase::BrowserGoogle, ImageCase::BrowserSpeedometer, ImageCase::BrowserGoogleSmp, ImageCase::BrowserSpeedometerSmp, ImageCase::MappingBenchmark, ImageCase::MemoryCompare, ImageCase::OwnerLedger])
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
    if matches!(selected_case,Some(ImageCase::Nvidia|ImageCase::NvidiaRetained|ImageCase::MesaNvidia|ImageCase::VkQuake|ImageCase::BrowserNvidia)) && (target != "x86_64" || !matches!(action.as_str(), "build" | "host-test")) {
        return Err("nvidia requires x86 build; execute through scripts/remote.sh run --case nvidia".into());
    }
    if selected_case.is_some_and(ImageCase::is_block) && !["aarch64","x86_64"].contains(&target.as_str()) {return Err("block requires one explicit target".into());}
    if matches!(selected_case,Some(ImageCase::Audio|ImageCase::BrowserAudio)) && !["aarch64","x86_64"].contains(&target.as_str()) {return Err("audio requires one explicit target".into());}
    if selected_case==Some(ImageCase::PrimaryIdle) && target!="aarch64" {return Err("primary idle probe requires explicit ARM target".into());}
    if matches!(selected_case,Some(ImageCase::BrowserVideo|ImageCase::BrowserDesktopMedia)) && !["aarch64","x86_64"].contains(&target.as_str()) {return Err("video/combined requires one explicit reviewed target".into());}
    if selected_case.is_some_and(ImageCase::is_smp) {
        if target == "all" { return Err("SMP requires one explicit architecture".into()); }
        if target == "x86_64" && !matches!(selected_case,Some(ImageCase::Ext4Namespace|ImageCase::Smp|ImageCase::SmpMemory|ImageCase::SmpScheduler|ImageCase::SmpRuntime|ImageCase::BrowserSmp|ImageCase::BrowserDesktopMedia)) {
            return Err("x86 SMP profile has no retained Host adapter".into());
        }
    }
    if selected_case.is_some_and(ImageCase::uses_large_browser_profile) && target != "aarch64" && !(target=="x86_64" && (matches!(selected_case,Some(ImageCase::BrowserNvidia|ImageCase::BrowserGpu|ImageCase::BrowserAudio|ImageCase::BrowserVideo|ImageCase::BrowserDesktopMedia)) || (matches!(selected_case,Some(ImageCase::BrowserExt4|ImageCase::BrowserGoogle)) && env::var_os("ALUMINOS_CURRENT_ENGINE").is_some()))) {
        return Err("diagnostic browser requires explicit --target aarch64".into());
    }
    if selected_case==Some(ImageCase::BrowserSmp)&&target!="x86_64"{return Err("preserved SMP browser requires explicit x86_64 profile".into());}
    if demo && (target != "x86_64" || selected_case != Some(ImageCase::Browser)) {
        return Err("demo requires x86_64 and the complete browser image".into());
    }
    if !["aarch64", "x86_64", "all"].contains(&target.as_str()) {
        return Err("invalid target".into());
    }
    if action=="run" && (target=="all" || selected_case.is_none()) {
        return Err("run requires one explicit --target and --case; host suites are not run".into());
    }
    Ok((if demo { "test".into() } else { action }, target, timeout, selected_case))
}
fn run() -> Result<()> {
    let requested: Vec<String> = env::args().skip(1).collect();
    if requested.first().map(String::as_str)==Some("verify-clock-evidence") {
        if requested.len()!=2{return Err("verify-clock-evidence requires one retained input JSON".into());}
        let input:serde_json::Value=serde_json::from_slice(&fs::read(&requested[1])?)?;
        println!("{}",xtask::clock_evidence::verify(&input)?);
        return Ok(());
    }
    let (action, target, timeout, selected_case) = parse_options(requested.iter().cloned())?;
    let _local_desktop=local_desktop_build(&action,&target,selected_case,env::var("ALUMINOS_LOCAL_DESKTOP").ok().as_deref())?;
    xtask::x86_wall_clock::select(&action,if target=="x86_64"{Arch::X86_64}else{Arch::Aarch64},selected_case,env::var("ALUMINOS_X86_WALL_CLOCK").ok().as_deref(),env::var("ALUMINOS_SHELL").as_deref()==Ok("1"),env::var("ALUMINOS_SHELL_INPUT").as_deref()==Ok("1"),env::var_os("ALUMINOS_LOCAL_DESKTOP").is_some())?;
    let current_engine = env::var("ALUMINOS_CURRENT_ENGINE").ok();
    if current_engine.is_some() && !current_engine_profile(&action, &target, selected_case) {
        return Err("current engine requires a native x86 qualification profile or browser-nvidia build (VFIO runs use frozen ESP)".into());
    }
    require_browser_engine(&action,selected_case,current_engine.is_some(),
        ["ALUMINOS_X86_CXX_ENTRY_ROOT","ALUMINOS_X86_CXX_BRIDGE_OBJECT","ALUMINOS_X86_BROWSER_CANDIDATE",
         "ALUMINOS_X86_TRIAL_STORE","ALUMINOS_ARM_BROWSER_CANDIDATE","ALUMINOS_ARM_TRIAL_STORE"]
            .iter().any(|name|env::var_os(name).is_some()))?;
    let idle_selector=env::var("ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS").ok();
    if let Ok(policy)=env::var("ALUMINOS_NATIVE_IDLE_POLICY") {
        xtask::desktop_media::idle_policy_feature(if target=="aarch64" {Arch::Aarch64}else{Arch::X86_64},
            selected_case.ok_or("native idle policy requires explicit case")?,Some(&policy),env::var("ALUMINOS_INPUT_LATENCY").as_deref()==Ok("1"))?;
    }
    if idle_selector.as_deref().is_some_and(|value|value!="0") {
        if target!="aarch64" {return Err("idle counters require explicit ARM target".into());}
        xtask::desktop_media::idle_feature(Arch::Aarch64,selected_case.ok_or("idle counters require explicit combined case")?,idle_selector.as_deref())?;
    }
    if selected_case==Some(ImageCase::BrowserVideo) {xtask::video::validate_selection_for_arch(if target=="x86_64"{Arch::X86_64}else{Arch::Aarch64},|key|env::var(key).ok())?;}
    let desktop_media_selection=if selected_case==Some(ImageCase::BrowserDesktopMedia) {
        Some(xtask::desktop_media::Selection::from_env_for_arch(if target=="x86_64"{Arch::X86_64}else{Arch::Aarch64})?)
    } else {None};
    let arches = match target.as_str() {
        "aarch64" => vec![Arch::Aarch64],
        "x86_64" => vec![Arch::X86_64],
        "all" => vec![Arch::Aarch64, Arch::X86_64],
        _ => return Err("invalid target".into()),
    };
    if matches!(selected_case,Some(ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4))&&action!="host-test"&&current_engine.is_none(){return Err("cxx-ext4 requires an authenticated native program manifest".into());}
    if matches!(selected_case,Some(ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4))&&env::var("ALUMINOS_MESA_BUILD").as_deref()==Ok("1"){return Err("ext4 C workload cannot be replaced by Mesa qualification".into());}
    if matches!(selected_case,Some(ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4|ImageCase::MesaNvidia|ImageCase::VkQuake)) && target != "x86_64" {
        return Err("cxx requires explicit --target x86_64".into());
    }
    if selected_case.is_some_and(ImageCase::is_browser) && target == "all" {
        return Err("browser requires one explicit target".into());
    }
    enforce_runner(&action, &target, selected_case)?;
    let root = root();
    if action=="run" && matches!(selected_case,Some(ImageCase::Ext4Namespace|ImageCase::BrowserExt4|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4)) {xtask::boot_disk::preflight(&root)?;}
    fs::create_dir_all(root.join("target/xtask"))?;
    let build_lock = fs::File::create(root.join("target/xtask/build.lock"))?;
    build_lock.lock()?;
    if action == "arch-check" {
        return architecture_check(&root);
    }
    let host_result = if action == "host-test" && selected_case==Some(ImageCase::VkQuake) {
        checked(Command::new("python3").args(["-B", "xtask/test_qemu_affinity.py"]).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "-p", "aluminos-virtio", "-p", "aluminos-desktop", "-p", "aluminos-hda"]).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "--manifest-path", "tests/browser-input/Cargo.toml", "--target-dir"])
            .arg(root.join("target/browser-input")).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-vfio-gpu.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/vkquake/test_prepare.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/vkquake/test_package.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/vkquake/test.py"]).current_dir(&root))
    } else if action == "host-test" && matches!(selected_case,Some(ImageCase::Nvidia|ImageCase::NvidiaRetained|ImageCase::MesaNvidia|ImageCase::VkQuake|ImageCase::BrowserNvidia)) {
        if selected_case == Some(ImageCase::BrowserNvidia) {clock_protocol_checks(&root)?;}
        if selected_case == Some(ImageCase::MesaNvidia) {
            checked(Command::new("cargo").args(["test", "-p", "aluminos-memory", "--test", "frames"]).current_dir(&root))?;
        }
        if matches!(selected_case,Some(ImageCase::MesaNvidia|ImageCase::BrowserNvidia)) {
            checked(Command::new("python3").arg("-B").arg(root.join("tests/desktop-ux/test_mesa_runtime.py")))?;
        }
        checked(Command::new("cargo").args(["test", "-p", "aluminos-scene"]).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "-p", "aluminos-desktop"]).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "-p", "aluminos-display"]).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "-p", "aluminos-platform"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-vfio-gpu.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-nvidia-control.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-nvidia-table-index.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-dma-fields.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-nvidia-shutdown.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-ux-trace-preemption.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-nvidia-copy.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-nvidia-copy-irq.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-nvidia-scanout.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-nvidia-direct.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-native-output-claim.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-completion-event.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-thread-records.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/test_sync.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/test_present_wait.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/test_irq_worker.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-compositor-batch.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/cxx/current/test_gpu_maintenance.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-compositor-stop.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-compositor-async.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-host-mask-depth.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "scripts/test-host-transaction.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/test_timestamps.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/test_native_dispatch.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "xtask/test_qemu_affinity.py"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "-m", "unittest", "test_trace_reader", "test_scanout_samples", "test_gpu_samples", "test_gpu_paint_samples", "test_scanout_capture", "test_scanout_drag", "test_compositor_input", "test_window_lifecycle", "test_shell_refresh", "test_shell_viewport", "test_input_samples", "test_browser_animation", "test_page_scanouts", "test_browser_scroll"]).current_dir(root.join("tests/desktop-ux")))?;
        if selected_case==Some(ImageCase::BrowserNvidia) {
            checked(Command::new("cargo").args(["test", "--manifest-path", "tests/browser-input/Cargo.toml", "--target-dir"])
                .arg(root.join("target/browser-input")).current_dir(&root))?;
        }
        checked(Command::new("cargo").args(["test", "-p", "xtask", "nvidia"]).current_dir(&root))?;
        // One invocation runs the platform regressions without reloading the
        // same test binary and replaying build diagnostics for every module.
        checked(Command::new("cargo").args(["test", "-p", "aluminos-platform-tests", "--lib"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/check_rust.py", "--work", "target/mesa"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/build_host.py", "--work", "target/mesa"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/build_nak.py", "--work", "target/mesa"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/check_compiler.py", "--work", "target/mesa"]).current_dir(&root))?;
        checked(Command::new("python3").args(["-B", "toolchains/mesa/check_nak.py", "--work", "target/mesa"]).current_dir(&root))
    } else if action=="test" && selected_case==Some(ImageCase::Browser) {
        browser_host_checks(&root)
    } else if action=="test" && selected_case==Some(ImageCase::Text) && target=="x86_64" {
        text_host_checks(&root)
    } else if action=="test" && selected_case==Some(ImageCase::Input) && target=="x86_64" {
        input_host_checks(&root)
    } else if action == "host-test" && selected_case == Some(ImageCase::GitExt4) {
        checked(Command::new("cargo").args(["test", "-p", "xtask", "--test", "block", "git_oracle_requires_real_repository_and_rejects_missing_head"]).current_dir(&root))
    } else if action == "host-test" && selected_case == Some(ImageCase::CxxExt4) {
        checked(Command::new("python3").arg("-B").arg(root.join("tests/desktop-ux/test_browser_profile.py")))?;
        checked(Command::new("python3").arg("-B").arg(root.join("tests/desktop-ux/test_gpu_samples.py")))?;
        checked(Command::new("python3").arg("-B").arg(root.join("scripts/test-vfio-gpu.py")))?;
        checked(Command::new("cargo").args(["test", "--offline", "--manifest-path"]).arg(root.join("tests/browser-input/Cargo.toml")).arg("shutdown_tests").current_dir(&root))?;
        checked(Command::new("python3").arg("-B").arg(root.join("tests/desktop-ux/test_scanout_drag.py")))?;
        checked(Command::new("cargo").args(["test", "--offline", "--manifest-path"]).arg(root.join("tests/architecture/Cargo.toml")).arg("ux_trace::tests").current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "--offline", "--manifest-path"]).arg(root.join("services/http/Cargo.toml")).args(["--test", "worker", "--test", "client"]).current_dir(&root))?;
        checked(Command::new("python3").arg(root.join("tests/native-contract/check.py")))?;
        checked(Command::new("cargo").args(["test", "--offline", "--manifest-path"]).arg(root.join("tests/personality-backend/Cargo.toml")).current_dir(&root))?;
        checked(Command::new("python3").args(["-B"]).arg(root.join("toolchains/cxx/current/test_rebuild_engine.py")))?;
        checked(Command::new("python3").args(["-B"]).arg(root.join("toolchains/cxx/current/test_freeze.py")))
    } else if action == "host-test" && selected_case == Some(ImageCase::Ext4Read) {
        checked(Command::new("cargo").args(["test", "-p", "xtask", "--lib", "--test", "launch", "--test", "display", "--test", "desktop_media", "--test", "x86_wall_clock"]).current_dir(&root))?;
        for script in ["tests/desktop-ux/test_x86.py", "tests/desktop-ux/test_arm.py", "scripts/test-gpu-mode-profile.py"] {
            checked(Command::new("python3").arg("-B").arg(root.join(script)))?;
        }
        checked(Command::new("python3").args(["-B", "-m", "unittest", "discover", "-s"]).arg(root.join("tests/shell-replay")))?;
        checked(Command::new("python3").args(["-B"]).arg(root.join("tests/build-pipeline/test_validators.py")))?;
        checked(Command::new("python3").args(["-B"]).arg(root.join("xtask/test_ext4_profile.py")))?;
        checked(Command::new("python3").args(["-B"]).arg(root.join("toolchains/ext4/test_browser_volume.py")))?;
        checked(Command::new("cargo").args(["test", "--locked", "-p", "aluminos-filesystem"]).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "--locked", "-p", "aluminos-scheduler"]).current_dir(&root))?;
        checked(Command::new("python3").arg(root.join("scripts/test-arch-check.py")))?;
        checked(Command::new("cargo").args(["test", "--locked", "--manifest-path"]).arg(root.join("personality/libc/runtime/Cargo.toml")).arg("--target-dir").arg(root.join("target/libc-native-runtime")).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "-p", "xtask", "--test", "block", "--test", "block_x86", "--test", "browser"]).current_dir(&root))
    } else if action == "host-test" && selected_case == Some(ImageCase::Ext4Namespace) {
        checked(Command::new("cargo").args(["test","-p","aluminos-platform-tests","--lib","service_publication"]).current_dir(&root))?;
        for script in ["scripts/test-arch-check.py","personality/browser-shell/test_compile_inputs.py"] {
            checked(Command::new("python3").arg(root.join(script)))?;
        }
        checked(Command::new("cargo").args(["test","-p","xtask","--lib","--bin","xtask","--test","block","--test","block_x86","--test","boot_disk"]).current_dir(&root))?;
        checked(Command::new("python3").arg(root.join("xtask/test_remote_display.py")))?;
        checked(Command::new("python3").arg(root.join("tests/browser-harness/test_contract.py")))?;
        checked(Command::new("python3").arg(root.join("toolchains/cxx/current/test_resources.py")))?;
        checked(Command::new("python3").arg(root.join("tests/native-contract/check.py")))
    } else if action == "host-test" && selected_case == Some(ImageCase::Block) {
        checked(Command::new("python3").args(["-B", "-m", "unittest", "discover", "-s", "toolchains/boot"]).current_dir(&root))?;
        checked(Command::new("cargo").args(["test", "-p", "aluminos-block", "-p", "aluminos-virtio", "--tests"]).current_dir(&root))
    } else if action == "test" || action == "host-test" {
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
    println!("Invocation: {}", invocation.display());
    let mut timings = xtask::timing::Timings::new(&invocation.join("timings.json"));
    fs::write(invocation.join("requested-command.json"), serde_json::to_vec_pretty(&requested)?)?;
    fs::write(
        invocation.join("host-result.txt"),
        if action=="run" {String::from("Skipped: focused guest run; no host suite claimed\n")}else{format!("{host_result:?}\n")},
    )?;
    if current_engine.is_some() && matches!(action.as_str(),"run"|"test")
        && matches!(selected_case,Some(ImageCase::BrowserExt4|ImageCase::Browser|ImageCase::BrowserGoogle)) {
        current_browser_preflight(&root,selected_case.unwrap())?;
    }
    // Native inputs stay at stable paths across run/test/build and image cases.
    let inputs = root.join("target/xtask/inputs").join(&target).join("current");
    fs::create_dir_all(&inputs)?;
    let source = root.clone();
    // Consumers resolve source references here; this is the live checkout, not a snapshot.
    std::os::unix::fs::symlink(&source, invocation.join("source"))?;
    checked(
        Command::new("python3")
            .arg(root.join("xtask/snapshot.py"))
            .arg("--record")
            .arg(&source)
            .arg(invocation.join("source-manifest.json")),
    )?;
    if arches.contains(&Arch::X86_64) && (selected_case.is_some_and(ImageCase::uses_network) || (selected_case.is_none() && action == "test")) {
        let input = env::var_os("ALUMINOS_NETWORK_CODE").map(PathBuf::from).unwrap_or_else(|| root.join("toolchains/firmware/evidence/artifacts/OVMF_CODE_4M.no-net.fd"));
        let frozen = invocation.join("network-firmware.fd");
        fs::copy(&input, &frozen)?;
        let hash = verify(&frozen, pin("OVMF_CODE_4M.no-net.fd"))?;
        fs::write(invocation.join("network-firmware.sha256"), format!("input={}\n{hash}", input.display()))?;
        let mut permissions = fs::metadata(&frozen)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&frozen, permissions)?;
    }
    if arches.contains(&Arch::X86_64) && (matches!(selected_case,Some(ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4|ImageCase::MesaNvidia|ImageCase::VkQuake)) || (selected_case.is_none() && action == "test")) {
        if let Some(selection) = &current_engine {
            let (manifest, digest) = selection.rsplit_once('@').ok_or("current engine requires manifest@sha256")?;
            if !Path::new(manifest).is_absolute() {return Err("current engine manifest must be absolute".into());}
            checked(Command::new("python3").arg(source.join(if matches!(selected_case,Some(ImageCase::CxxExt4|ImageCase::GitExt4)) {"toolchains/ext4/package_program.py"} else {"toolchains/cxx/current/freeze.py"}))
                .arg(manifest).arg(digest).arg(inputs.join("cxx-inputs")).args(if selected_case==Some(ImageCase::GitExt4){vec!["--git"]}else{vec![]}))?;
        } else {
            checked(Command::new("python3").arg(source.join("toolchains/cxx/native-inputs.py"))
                .arg(inputs.join("cxx-inputs")))?;
        }
    }
    if selected_case.is_some_and(ImageCase::is_browser) {
        let selection=current_engine.as_ref().ok_or("current browser engine required")?;
        let (manifest,digest)=selection.rsplit_once('@').ok_or("current engine requires manifest@sha256")?;
        if !Path::new(manifest).is_absolute() {return Err("current engine manifest must be absolute".into());}
        checked(Command::new("python3").arg(source.join("toolchains/cxx/current/freeze.py"))
            .arg(manifest).arg(digest).arg(inputs.join("browser-inputs")))?;
    }
    if let Some(selection)=&desktop_media_selection {
        checked(Command::new("python3").arg(source.join("xtask/prepare_desktop_media.py"))
            .arg(&selection.commands).arg(&selection.assets).arg(inputs.join("desktop-media-inputs")).args(["--target",&target]))?;
        fs::write(invocation.join("desktop-media-selection.json"),serde_json::to_vec_pretty(&serde_json::json!({
            "origin":selection.origin,"url":xtask::desktop_media::URL,"endpoint":"10.0.2.2:18444","memory_mib":8192,"cpus":4,"test_cpus":[1],"audio":selection.audio,
        }))?)?;
    }
    if selected_case.is_some_and(ImageCase::uses_browser_audio) {
        if env::var("ALUMINOS_AUDIO_NEGATIVE").as_deref()==Ok("1") {
            if env::var_os("ALUMINOS_AUDIO_PLATFORM").is_some(){return Err("negative audio must use original unavailable platform hook".into());}
            fs::write(invocation.join("audio-platform-selection.txt"),"upstream-unavailable-negative\n")?;
        } else {
            let selection=env::var("ALUMINOS_AUDIO_PLATFORM").map_err(|_|"audio requires explicit ALUMINOS_AUDIO_PLATFORM path@sha256")?;
            checked(Command::new("python3").arg(source.join("personality/browser-audio/freeze.py"))
                .arg(&selection).arg(inputs.join("audio-platform.o")).args(["--target",&target]))?;
            fs::write(invocation.join("audio-platform-selection.txt"),selection)?;
        }
    }
    if env::var_os("ALUMINOS_CODEC_ADAPTER").is_some() {
        return Err("codec replacement withdrawn: preserve Ladybird execution semantics".into());
    }
    fs::write(invocation.join("build-inputs.txt"), format!("{}\n", inputs.display()))?;
    record_provenance(&invocation)?;
    timings.finish("prepare-inputs")?;
    let suite = ImageCase::suite();
    for arch in arches {
        let cases: &[ImageCase] = if let Some(case) = &selected_case {
            std::slice::from_ref(case)
        } else if action == "test" {
            &suite
        } else {
            &[ImageCase::Pass]
        };
        for &case in cases {
            if matches!(case, ImageCase::Threads | ImageCase::Text | ImageCase::Cxx) && arch != Arch::X86_64 {
                if selected_case.is_some() { return Err("selected image is x86-only".into()); }
                continue;
            }
            let fat = build(&source, &invocation, &inputs, arch, case)?;
            timings.finish(&format!("build-{}-{}", arch.name(), case.id()))?;
            if action == "test" || action == "run" {
                boot(&source, &invocation, &inputs, arch, &fat, case, timeout)?;
                timings.finish(&format!("boot-check-{}-{}", arch.name(), case.id()))?;
            }
        }
    }
    host_result
}

#[cfg(test)]
mod evidence_tests {
    use super::*;
    #[test]
    fn browser_stop_delay_is_explicit_and_bounded() {
        assert_eq!(super::browser_stop_delay(true,Some("25000")).unwrap(),25000);
        assert_eq!(super::browser_stop_delay(true,None).unwrap(),60000);
        for value in ["0","999","240001","bad"] {assert!(super::browser_stop_delay(true,Some(value)).is_err());}
        assert!(super::browser_stop_delay(false,Some("25000")).is_err());
    }
    #[test]
    fn native_browser_graphics_rejects_missing_renderer_before_build() {
        use super::{require_native_browser_graphics as check,ImageCase};
        assert!(check(ImageCase::BrowserNvidia,Some("1"),Some("1")).is_ok());
        for (mesa,skia) in [(None,None),(Some("1"),None),(Some("1"),Some("0")),(None,Some("1"))] {
            assert!(check(ImageCase::BrowserNvidia,mesa,skia).is_err());
        }
        assert!(check(ImageCase::MesaNvidia,Some("1"),None).is_ok());
    }

    #[test]
    fn browser_preflight_and_launch_share_qemu_selection() {
        for case in [ImageCase::BrowserExt4,ImageCase::ProfileExt4,ImageCase::CxxExt4,ImageCase::GitExt4] {
            let (binary,_,pin)=standard_x86_qemu(case,|key|(key=="QEMU_SMP_ROOT").then(||PathBuf::from("/smp"))).unwrap();
            assert_eq!(binary,Path::new("/smp/build/qemu-system-x86_64"));
            assert_eq!(pin,"qemu_smp_binary");
            assert!(standard_x86_qemu(case,|key|(key=="QEMU_NETWORK_ROOT").then(||PathBuf::from("/old"))).is_err());
        }
        assert!(require_current_skia(true).is_ok());
        assert!(require_current_skia(false).is_err());
        for case in [ImageCase::Browser,ImageCase::BrowserGoogle] {
            let (binary,roms,pin)=standard_x86_qemu(case,|key|(key=="HOME").then(||PathBuf::from("/runner"))).unwrap();
            assert_eq!(binary,Path::new("/runner/qemu-tsc-deadline-net-header/build/qemu-system-x86_64"));
            assert_eq!(roms,Path::new("/runner/qemu-tsc-deadline-net-header/src/qemu-8.2.2/pc-bios"));
            assert_eq!(pin,"qemu_network_binary");
            let (binary,_,_)=standard_x86_qemu(case,|key|(key=="QEMU_NETWORK_ROOT").then(||PathBuf::from("/explicit"))).unwrap();
            assert_eq!(binary,Path::new("/explicit/build/qemu-system-x86_64"));
            assert!(standard_x86_qemu(case,|_|None).is_err());
        }
    }
    #[test]
    fn browser_selection_cannot_restore_retired_archives() {
        for action in ["build","run","test"] {
            for case in [ImageCase::Browser,ImageCase::BrowserGoogle,ImageCase::BrowserNvidia,ImageCase::BrowserGpu,ImageCase::BrowserAudio] {
                assert!(require_browser_engine(action,Some(case),false,false).is_err());
                assert!(require_browser_engine(action,Some(case),true,false).is_ok());
                assert!(require_browser_engine(action,Some(case),true,true).is_err());
            }
        }
        assert!(require_browser_engine("build",Some(ImageCase::Pass),false,false).is_ok());
        assert!(require_browser_engine("host-test",None,false,false).is_ok());
    }
    #[test]
    fn current_engine_is_scoped_to_native_qualification() {
        assert!(current_browser_runner_allowed("spark-a862","run","x86_64",Some(ImageCase::Browser),true));
        assert!(!current_browser_runner_allowed("spark-a862","run","x86_64",Some(ImageCase::Browser),false));
        assert!(!current_browser_runner_allowed("desktop","run","x86_64",Some(ImageCase::Browser),true));
        assert!(!current_browser_runner_allowed("spark-a862","run","x86_64",Some(ImageCase::BrowserNvidia),true));
        for action in ["build", "run", "test"] {
            for case in [ImageCase::Cxx, ImageCase::MesaNvidia, ImageCase::Browser, ImageCase::BrowserGoogle] {
                assert!(current_engine_profile(action, "x86_64", Some(case)));
                assert!(!current_engine_profile(action, "aarch64", Some(case)));
            }
            assert_eq!(current_engine_profile(action, "x86_64", Some(ImageCase::BrowserNvidia)), action == "build");
            for case in [None, Some(ImageCase::Nvidia)] {
                assert!(!current_engine_profile(action, "x86_64", case));
            }
        }
        assert!(!current_engine_profile("host-test", "x86_64", Some(ImageCase::Cxx)));
    }
    #[test]
    fn nvidia_is_explicit_and_uses_only_its_own_contract() {
        for action in ["build", "host-test"] {
            assert!(parse_options([action,"--target","x86_64","--case","nvidia"].map(str::to_owned).into_iter()).is_ok());
        }
        for (action, target) in [("build","all"), ("build","aarch64"), ("run","x86_64"), ("test","x86_64")] {
            assert!(parse_options([action,"--target",target,"--case","nvidia"].map(str::to_owned).into_iter()).is_err());
        }
        assert!(!ImageCase::suite().contains(&ImageCase::Nvidia));
        let contract = xtask::launch::contract_for_case(Arch::X86_64, ImageCase::Nvidia);
        assert!(contract.windows(b"native-dma=vfio-iommu-direct-coherent-v1".len()).any(|s| s == b"native-dma=vfio-iommu-direct-coherent-v1"));
        assert_ne!(contract, xtask::launch::contract_for_case(Arch::X86_64, ImageCase::Pass));
        assert!(limine_config(Arch::X86_64, ImageCase::Nvidia).contains("aluminos-launch-v2"));
    }
    #[test]
    fn nvidia_retained_is_explicit_and_reuses_the_authenticated_gpu_contract() {
        for action in ["build","host-test"] {
            assert!(parse_options([action,"--target","x86_64","--case","nvidia-retained"].map(str::to_owned).into_iter()).is_ok());
        }
        for target in ["all","aarch64"] {
            assert!(parse_options(["build","--target",target,"--case","nvidia-retained"].map(str::to_owned).into_iter()).is_err());
        }
        assert!(!ImageCase::suite().contains(&ImageCase::NvidiaRetained));
        assert_eq!(xtask::launch::contract_for_case(Arch::X86_64,ImageCase::NvidiaRetained),
            xtask::launch::contract_for_case(Arch::X86_64,ImageCase::Nvidia));
        assert!(limine_config(Arch::X86_64,ImageCase::NvidiaRetained).contains("aluminos-launch-v2"));
    }
    #[test]
    fn browser_fixture_is_explicit_and_scoped_to_native_browser() {
        assert!(!browser_fixture(Arch::X86_64,ImageCase::BrowserNvidia,None).unwrap());
        assert!(!browser_fixture(Arch::X86_64,ImageCase::BrowserNvidia,Some("0")).unwrap());
        assert!(browser_fixture(Arch::X86_64,ImageCase::BrowserNvidia,Some("1")).unwrap());
        for value in ["", "2", "https://example.com/"] {
            assert!(browser_fixture(Arch::X86_64,ImageCase::BrowserNvidia,Some(value)).is_err());
        }
        assert!(browser_fixture(Arch::Aarch64,ImageCase::BrowserNvidia,Some("1")).is_err());
        assert!(browser_fixture(Arch::X86_64,ImageCase::MesaNvidia,Some("1")).is_err());
    }

    #[test]
    fn nvidia_browser_uses_native_display_and_a_separate_network_contract() {
        for action in ["build", "host-test"] {
            assert!(parse_options([action,"--target","x86_64","--case","browser-nvidia"].map(str::to_owned).into_iter()).is_ok());
        }
        for (action,target) in [("build","all"),("build","aarch64"),("run","x86_64"),("test","x86_64")] {
            assert!(parse_options([action,"--target",target,"--case","browser-nvidia"].map(str::to_owned).into_iter()).is_err());
        }
        let case=ImageCase::BrowserNvidia;
        assert!(!ImageCase::suite().contains(&case));
        assert!(case.is_browser() && case.uses_display() && case.uses_network());
        assert!(!case.uses_gpu()); // This flag requests an emulated virtio GPU.
        let contract=xtask::launch::network_contract_for_case(Arch::X86_64,case);
        assert_eq!(contract,include_bytes!("../../board/qemu-q35/browser-nvidia-launch-contract.txt"));
        assert_ne!(contract,xtask::launch::contract_for_case(Arch::X86_64,ImageCase::NvidiaRetained));
        let config=limine_config(Arch::X86_64,case);
        assert!(config.contains("aluminos-launch-v3"));
        assert!(config.contains("aluminos-browser-resources"));
    }
    #[test]
    fn mesa_nvidia_requires_explicit_hardware_profile_without_browser_resources() {
        let case=ImageCase::MesaNvidia;
        for action in ["build","host-test"] {
            assert!(parse_options([action,"--target","x86_64","--case","mesa-nvidia"].map(str::to_owned).into_iter()).is_ok());
        }
        for (action,target) in [("build","all"),("build","aarch64"),("run","x86_64"),("test","x86_64")] {
            assert!(parse_options([action,"--target",target,"--case","mesa-nvidia"].map(str::to_owned).into_iter()).is_err());
        }
        assert!(!ImageCase::suite().contains(&case));
        assert!(!case.is_browser() && !case.uses_gpu());
        assert!(case.uses_network() && case.uses_display());
        assert!(native_float_target(Arch::X86_64,case,false).unwrap());
        let config=limine_config(Arch::X86_64,case);
        assert!(config.contains("aluminos-launch-v3") && config.contains("aluminos-https-root-v1"));
        assert!(!config.contains("browser-resources"));
        assert_eq!(xtask::launch::network_contract_for_case(Arch::X86_64,case),include_bytes!("../../board/qemu-q35/browser-nvidia-launch-contract.txt"));
    }
    #[test]
    fn block_requires_one_explicit_target_on_both_boards() {
        for case in ["ext4-namespace","ext4-replay","ext4-read","block","block-ro","block-short-used","block-bad-used-id","block-timeout"] {
            for target in ["x86_64","aarch64"] {
                assert!(parse_options(["run","--target",target,"--case",case].map(str::to_owned).into_iter()).is_ok());
            }
            assert!(parse_options(["run","--target","all","--case",case].map(str::to_owned).into_iter()).is_err());
        }
    }
    #[test]
    fn x86_gpu_admission_is_explicit_and_keeps_other_large_profiles_closed() {
        let parse=|target:&str,case:&str|parse_options(["build","--target",target,"--case",case].map(str::to_owned).into_iter());
        assert!(parse("x86_64","browser-gpu").is_ok());
        assert!(parse("aarch64","browser-gpu").is_ok());
        assert!(parse("all","browser-gpu").is_err());
        assert!(parse("x86_64","browser-audio").is_ok());
        assert!(parse("x86_64","browser-video").is_ok());
        assert!(parse("x86_64","browser-desktop-media").is_ok());
        for case in ["browser-google","browser-speedometer"] {
            assert!(parse("x86_64",case).is_err());
        }
    }
    #[test]
    fn audio_negative_discards_inherited_platform_object() {
        let mut cmd=Command::new("cargo");
        cmd.env("ALUMINOS_AUDIO_PLATFORM_OBJECT","/stale/platform.o");
        audio_platform_build_env(&mut cmd,Path::new("/frozen"),true);
        assert_eq!(cmd.get_envs().find(|(key,_)|*key=="ALUMINOS_AUDIO_PLATFORM_OBJECT").unwrap().1,None);
        audio_platform_build_env(&mut cmd,Path::new("/frozen"),false);
        assert_eq!(cmd.get_envs().find(|(key,_)|*key=="ALUMINOS_AUDIO_PLATFORM_OBJECT").unwrap().1,Some(std::ffi::OsStr::new("/frozen/audio-platform.o")));
    }
    #[test]
    fn native_float_abi_is_explicit_and_the_negative_cannot_enter_browser_profiles() {
        for case in [ImageCase::Cxx,ImageCase::Browser,ImageCase::BrowserSmp] {
            assert!(native_float_target(Arch::X86_64,case,false).unwrap());
            assert!(!native_float_target(Arch::Aarch64,case,false).unwrap());
        }
        assert!(!native_float_target(Arch::X86_64,ImageCase::Cxx,true).unwrap());
        assert!(native_float_target(Arch::X86_64,ImageCase::BrowserSmp,true).is_err());
        assert!(native_float_target(Arch::Aarch64,ImageCase::Cxx,true).is_err());
        let spec:serde_json::Value=serde_json::from_str(include_str!("../../arch/x86_64/x86_64-unknown-none.json")).unwrap();
        assert_ne!(spec["rustc-abi"],"softfloat");
        assert_eq!(spec["disable-redzone"],true);
        assert!(spec["features"].as_str().unwrap().split(',').any(|f|f=="+sse2"));
    }
    #[test]
    fn owner_ledger_case_is_explicit_and_arm_only() {
        let parse = |args:&[&str]|parse_options(args.iter().map(|s|s.to_string()));
        assert_eq!(parse(&["run","--target","aarch64","--case","owner-ledger"]).unwrap().3,Some(ImageCase::OwnerLedger));
        assert!(parse(&["run","--target","x86_64","--case","owner-ledger"]).is_err());
        assert!(parse(&["run","--case","owner-ledger"]).is_err());
        assert!(!ImageCase::ALL.contains(&ImageCase::OwnerLedger));
        assert!(!ImageCase::OwnerLedger.is_diagnostic_browser());
    }
    #[test]
    fn mapping_case_is_explicit_arm_only_without_changing_browser_profiles() {
        let parse = |args:&[&str]|parse_options(args.iter().map(|s|s.to_string()));
        let (_,_,_,case)=parse(&["run","--target","aarch64","--case","mapping-benchmark"]).unwrap();
        assert_eq!(case,Some(ImageCase::MappingBenchmark));
        assert!(parse(&["run","--target","x86_64","--case","mapping-benchmark"]).is_err());
        assert!(parse(&["run","--case","mapping-benchmark"]).is_err());
        assert_eq!(limine_config(Arch::Aarch64,ImageCase::MappingBenchmark),limine_config(Arch::Aarch64,ImageCase::BrowserGoogle));
        let paths=Path::new("/tmp/example");
        let args=qemu_args_for_case(Arch::Aarch64,paths,paths,paths,ImageCase::MappingBenchmark);
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,ImageCase::MappingBenchmark,&args).is_ok());
        assert!(!ImageCase::MappingBenchmark.is_diagnostic_browser());
        assert!(!ImageCase::ALL.contains(&ImageCase::MappingBenchmark));
    }
    #[test]
    fn memory_compare_is_focused_arm_runtime_case() {
        let parse = |args:&[&str]|parse_options(args.iter().map(|s|s.to_string()));
        let (_,_,_,case)=parse(&["run","--target","aarch64","--case","memory-compare"]).unwrap();
        assert_eq!(case,Some(ImageCase::MemoryCompare));
        assert!(parse(&["run","--target","x86_64","--case","memory-compare"]).is_err());
        assert!(parse(&["run","--case","memory-compare"]).is_err());
        assert!(ImageCase::MemoryCompare.is_runtime_benchmark());
        assert_eq!(limine_config(Arch::Aarch64,ImageCase::MemoryCompare),limine_config(Arch::Aarch64,ImageCase::BrowserGoogle));
    }

    #[test]
    fn speedometer_case_is_explicit_arm_only_and_default120() {
        let parse = |args:&[&str]|parse_options(args.iter().map(|s|s.to_string()));
        let (_,_,timeout,case)=parse(&["run","--target","aarch64","--case","browser-speedometer"]).unwrap();
        assert_eq!(timeout,Duration::from_secs(120));assert_eq!(case,Some(ImageCase::BrowserSpeedometer));
        assert!(parse(&["run","--target","x86_64","--case","browser-speedometer"]).is_err());
        assert!(parse(&["build","--case","browser-speedometer"]).is_err());
        assert_eq!(limine_config(Arch::Aarch64,ImageCase::BrowserSpeedometer),limine_config(Arch::Aarch64,ImageCase::BrowserGoogle));
    }
    #[test]
    fn google_launch_marker_is_distinct_without_changing_other_network_images() {
        let google=limine_config(Arch::Aarch64,ImageCase::BrowserGoogle);
        assert!(google.contains("module_string: aluminos-launch-v5\n"));
        assert!(!google.contains("module_string: aluminos-launch-v3\n"));
        for arch in [Arch::Aarch64,Arch::X86_64] {
            for case in [ImageCase::Network,ImageCase::Browser] {
                let normal=limine_config(arch,case);
                assert!(normal.contains("module_string: aluminos-launch-v3\n"));
                assert!(!normal.contains("module_string: aluminos-launch-v5\n"));
            }
        }
    }
    #[test]
    fn google_case_is_explicit_arm_only_and_keeps_deadline() {
        let parse = |args: &[&str]| parse_options(args.iter().map(|s| s.to_string()));
        let (_,target,timeout,case)=parse(&["run","--target","aarch64","--case","browser-google"]).unwrap();
        assert_eq!(target,"aarch64");assert_eq!(timeout,Duration::from_secs(120));
        let case=case.unwrap();assert_eq!(case,ImageCase::BrowserGoogle);
        assert!(case.is_browser() && case.uses_network() && case.uses_display());
        assert_eq!(case.feature(),Some("test-browser-google"));
        assert!(parse(&["run","--target","x86_64","--case","browser-google"]).is_err());
        assert!(parse(&["build","--case","browser-google"]).is_err());
    }
    #[test]
    fn demo_selects_complete_x86_browser_pipeline() {
        let parse = |args: &[&str]| parse_options(args.iter().map(|s| s.to_string()));
        let demo = parse(&["demo"]).unwrap();
        let explicit = parse(&["test", "--target", "x86_64", "--case", "browser", "--timeout", "440"]).unwrap();
        assert_eq!(demo, explicit);
        assert_eq!(parse(&["demo", "--target", "x86_64", "--case", "browser", "--timeout", "240"]).unwrap().2, Duration::from_secs(240));
        for args in [vec!["demo", "--target", "all"], vec!["demo", "--target", "aarch64"],
            vec!["demo", "--case", "pass"], vec!["demo", "--case", "display"],
            vec!["demo", "--case", "cxx"], vec!["demo", "--case", "invalid"],
            vec!["demo", "--timeout", "0"], vec!["demo", "--target"], vec!["demo", "--bogus"]] {
            assert!(parse(&args).is_err(), "accepted {args:?}");
        }
        let ordinary = parse(&["test"]).unwrap();
        assert_eq!(ordinary.1, "all");
        assert_eq!(ordinary.2, Duration::from_secs(120));
        assert_eq!(ordinary.3, None);
    }
    #[test]
    fn display_resolution_is_entry_local_and_case_specific() {
        assert_eq!(limine_config(Arch::X86_64, ImageCase::Display), "timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n    module_path: boot():/launch-contract\n    module_string: aluminos-launch-v2\n    resolution: 1024x768x32\n");
        for case in ImageCase::ALL {
            assert_eq!(
                limine_config(Arch::X86_64, case).contains("resolution:"),
                case.uses_display()
            );
        }
    }
    #[test]
    fn network_config_and_closed_fat_modules() {
        let config = limine_config(Arch::X86_64, ImageCase::Network);
        assert_eq!(config, limine_config(Arch::X86_64, ImageCase::Cxx).replace("aluminos-launch-v4","aluminos-launch-v3"));
        assert!(config.contains("module_string: aluminos-launch-v3\n"));
        for (name, marker) in xtask::network::MODULES {
            assert!(config.contains(&format!("module_path: boot():/{name}\n    module_string: {marker}\n")));
            assert!(!limine_config(Arch::X86_64, ImageCase::Display).contains(marker));
        }
        let directory = env::temp_dir().join(format!("closed-fat-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let files: Vec<_> = ["kernel", "limine.conf", "launch-contract", "boot-time", "https-root.der", "https-nonce"].map(|name| directory.join(name)).into();
        for path in &files { fs::write(path, b"fixture").unwrap(); }
        assert!(verify_closed_fat(&directory, &files).is_ok());
        fs::write(directory.join("unexpected.efi"), b"extra").unwrap();
        assert!(verify_closed_fat(&directory, &files).is_err());
        fs::remove_file(directory.join("unexpected.efi")).unwrap();
        fs::remove_file(&files[3]).unwrap();
        assert!(verify_closed_fat(&directory, &files).is_err());
        fs::remove_dir_all(directory).unwrap();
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

#[cfg(test)]
#[path = "../../tests/browser-harness/browser.rs"]
mod browser_harness_tests;

#[cfg(test)]
mod x86_smp_config_tests {
    use super::*;
    #[test]
    fn launch_module_marker_tracks_the_exact_selected_contract() {
        for arch in [Arch::X86_64,Arch::Aarch64] {
            for case in [ImageCase::Pass,ImageCase::Smp,ImageCase::Gpu,ImageCase::Network,ImageCase::BrowserGpu,ImageCase::BrowserGoogleSmp] {
                let contract=if case.uses_network(){xtask::launch::network_contract_for_case(arch,case)}else{xtask::launch::contract_for_case(arch,case)};
                let header=std::str::from_utf8(contract).unwrap().lines().next().unwrap();
                let version=header.strip_prefix("AluminOS trusted launch v").unwrap();
                let config=limine_config(arch,case);
                assert_eq!(config.lines().filter(|line|line.contains("module_string: aluminos-launch-")).collect::<Vec<_>>(),
                    [format!("    module_string: aluminos-launch-v{version}")]);
            }
        }
    }
}

#[cfg(test)]
mod runner_regression {
    #[test]
    fn mind_host_checks_use_the_native_lane_without_admitting_spark_guest_launches() {
        for action in ["host-test", "arch-check"] {
            assert!(super::host_runner_allowed("lunarempire", action, "x86_64"));
            assert!(!super::host_runner_allowed("lunarempire", action, "aarch64"));
        }
        for action in ["run", "test", "build"] {
            assert!(!super::host_runner_allowed("lunarempire", action, "x86_64"));
        }
    }
    #[test]
    fn authorized_sparks_only() {
        for host in ["spark-13c3", "spark-a862", "spark-acb5"] {
            assert!(super::runner_allowed(host), "{host}");
        }
        for host in ["", "desktop", "spark-1", "spark-13c3.example", "spark-13c3\n"] {
            assert!(!super::runner_allowed(host), "{host:?}");
        }
    }
}

#[cfg(test)]
mod shell_input_regression {
    use super::*;
    #[test]
    fn finite_input_is_explicit_and_does_not_change_unselected_profiles() {
        assert_eq!(shell_input_feature(Arch::Aarch64,ImageCase::BrowserGpu,Some("1"),true,false).unwrap(),Some("test-browser-shell-input"));
        assert_eq!(shell_input_feature(Arch::X86_64,ImageCase::BrowserGpu,Some("1"),true,false).unwrap(),Some("test-browser-shell-input"));
        for arch in [Arch::Aarch64,Arch::X86_64] {for case in [ImageCase::Browser,ImageCase::BrowserGpu,ImageCase::BrowserDesktopMedia,ImageCase::BrowserAudio] {
            assert_eq!(shell_input_feature(arch,case,None,true,true).unwrap(),None);
        }}
    }
    #[test]
    fn input_rejects_wrong_host_profile_and_conflicting_url_modes() {
        for selector in ["","0","yes","1\n"] {assert!(shell_input_feature(Arch::Aarch64,ImageCase::BrowserGpu,Some(selector),true,false).is_err());}
        for case in [ImageCase::Browser,ImageCase::BrowserDesktopMedia,ImageCase::BrowserAudio] {assert!(shell_input_feature(Arch::Aarch64,case,Some("1"),true,false).is_err());}
        assert!(shell_input_feature(Arch::X86_64,ImageCase::BrowserGpu,Some("1"),false,false).is_err());
        assert!(shell_input_feature(Arch::Aarch64,ImageCase::BrowserGpu,Some("1"),false,false).is_err());
        assert!(shell_input_feature(Arch::Aarch64,ImageCase::BrowserGpu,Some("1"),true,true).is_err());
    }
}

#[cfg(test)]
mod video_case_admission {
    #[test]
    fn media_requires_one_explicit_target_before_any_provisioning() {
        let parse=|target:&str|super::parse_options(["run","--target",target,"--case","browser-video"].into_iter().map(str::to_owned));
        assert_eq!(parse("aarch64").unwrap().3,Some(xtask::ImageCase::BrowserVideo));
        assert_eq!(parse("x86_64").unwrap().3,Some(xtask::ImageCase::BrowserVideo));
        assert!(parse("all").is_err());
    }
}

#[cfg(test)]
mod derp_origin_regression {
    use super::*;
    #[test]
    fn native_app_origin_is_narrow_and_preserves_arm_profiles() {
        assert!(derp_origin_allowed(Arch::X86_64,ImageCase::BrowserGpu));
        assert!(derp_origin_allowed(Arch::X86_64,ImageCase::BrowserDesktopMedia));
        for case in [ImageCase::Browser,ImageCase::BrowserAudio,ImageCase::BrowserVideo,ImageCase::Gpu] {
            assert!(!derp_origin_allowed(Arch::X86_64,case));
        }
        for case in ImageCase::ALL {
            assert_eq!(derp_origin_allowed(Arch::Aarch64,case),case.is_diagnostic_browser());
        }
    }
}

#[cfg(test)]
mod local_desktop_regression {
    use super::*;
    #[test]
    fn local_profile_is_build_only_and_never_changes_default_test_admission() {
        assert!(!local_desktop_build("run","aarch64",Some(ImageCase::BrowserGpu),None).unwrap());
        assert!(local_desktop_build("build","x86_64",Some(ImageCase::BrowserDesktopMedia),Some("1")).unwrap());
        for action in ["run","test","host-test","demo"] {
            assert!(local_desktop_build(action,"x86_64",Some(ImageCase::BrowserDesktopMedia),Some("1")).is_err());
        }
        for (target,case,value) in [("aarch64",ImageCase::BrowserDesktopMedia,"1"),("x86_64",ImageCase::BrowserGpu,"1"),("x86_64",ImageCase::BrowserDesktopMedia,"0")] {
            assert!(local_desktop_build("build",target,Some(case),Some(value)).is_err());
        }
    }
    #[test]
    fn native_host_contract_keeps_the_qualified_guest_hardware() {
        let fields=|text:&str|text.lines().filter_map(|line|line.split_once('=')).map(|(k,v)|(k.to_owned(),v.to_owned())).collect::<std::collections::BTreeMap<_,_>>();
        let base=fields(include_str!("../../board/qemu-q35/browser-desktop-media-launch-contract.txt"));
        let actual=fields(include_str!("../../board/qemu-q35/local-desktop-launch-contract.txt"));
        for (key,value) in &base {
            if !["qemu-sha256","libslirp-sha256","audio-backend","cpu","host-app-origin"].contains(&key.as_str()){assert_eq!(actual.get(key),Some(value),"{key}");}
        }
        assert_eq!(actual["qemu-sha256"],pin("qemu_x86_desktop_input_binary"));
        assert_eq!(actual["libslirp-sha256"],pin("libslirp_x86_desktop_audio_shared"));
        assert_eq!(actual["host-architecture"],"x86_64");
        assert_eq!(actual["accelerator"],"kvm");
        assert_eq!(actual["cpu"],"host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce");
        assert_eq!(actual["wall-clock-policy"],"fresh-launch-stamp-plus-invariant-kvm-tsc");
        assert_eq!(actual["default-app-server"],"http://127.0.0.1:3001");
        assert_eq!(actual["app-server-mode"],"external-network-client-via-host-gateway");
    }
}
