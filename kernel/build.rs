use std::{env, fs, path::PathBuf};
fn main() {
    nvidia_firmware();
    println!("cargo:rerun-if-env-changed=ALUMINOS_NAK_IMAGE");
    if env::var_os("CARGO_FEATURE_TEST_NVIDIA_COMPUTE").is_some() {
        let path=PathBuf::from(env::var_os("ALUMINOS_NAK_IMAGE").expect("NAK compiler artifact required"));
        assert!(path.is_absolute());
        println!("cargo:rerun-if-changed={}",path.display());
        fs::copy(&path,PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("compute-image.bin")).expect("copy NAK artifact");
    }
    derp_assets();
    derp_library();
    let cxx = env::var_os("CARGO_FEATURE_TEST_CXX").is_some();
    let browser = env::var_os("CARGO_FEATURE_TEST_BROWSER").is_some();
    assert!(!browser || cxx, "browser requires native C++ runtime");
    assert!(env::var_os("CARGO_FEATURE_TEST_BROWSER_GPU").is_none()
        || env::var_os("CARGO_FEATURE_TEST_SMP").is_none()
        || env::var_os("CARGO_FEATURE_TEST_BROWSER_GPU_SMP").is_some(), "GPU browser SMP requires its explicit profile");
    assert!(env::var_os("CARGO_FEATURE_TEST_GPU").is_none()
        || env::var_os("CARGO_FEATURE_TEST_NETWORK").is_none()
        || env::var_os("CARGO_FEATURE_TEST_BROWSER_GPU").is_some(), "network GPU requires explicit browser GPU contract");
    let cases = [
        ("CAPACITY", "Capacity"),
        ("MALFORMED_TABLE", "MalformedTable"),
        ("WRITE_TEXT", "WriteText"),
        ("WRITE_RODATA", "WriteRodata"),
        ("EXECUTE_DATA", "ExecuteData"),
        ("RETIRED_ALIAS", "RetiredAlias"),
    ];
    let selected: Vec<_> = cases
        .iter()
        .filter(|(feature, _)| {
            env::var_os(format!("CARGO_FEATURE_TEST_MEMORY_{feature}")).is_some()
        })
        .collect();
    let component_fatal = env::var_os("CARGO_FEATURE_TEST_COMPONENT_FATAL").is_some();
    let input = env::var_os("CARGO_FEATURE_TEST_INPUT").is_some();
    let network = env::var_os("CARGO_FEATURE_TEST_NETWORK").is_some();
    let threads = env::var_os("CARGO_FEATURE_TEST_THREADS").is_some();
    let display = env::var_os("CARGO_FEATURE_TEST_DISPLAY").is_some();
    let post_group = env::var_os("CARGO_FEATURE_TEST_MEMORY_POST").is_some();
    let probe_enabled = env::var_os("CARGO_FEATURE_TEST_MEMORY").is_some();
    let deliberate_failure = env::var_os("CARGO_FEATURE_TEST_FAIL").is_some();
    assert!(
        (selected.is_empty() && !probe_enabled && !post_group)
            || (!post_group && selected.len() == 1 && probe_enabled && !deliberate_failure)
            || (post_group && selected.is_empty() && probe_enabled && !deliberate_failure),
        "memory images require one focused case or the post-activation suite, and no test-fail"
    );
    assert!(
        !component_fatal || (!probe_enabled && !deliberate_failure),
        "component fatal image excludes memory and test-fail images"
    );
    assert!(
        !display || (!probe_enabled && !deliberate_failure && !component_fatal),
        "display image excludes all failure and memory probe images"
    );
    let selection = if post_group {
        "const SELECTED_MEMORY_CASE: memory_probe::Case = memory_probe::Case::WriteText;\nconst SELECTED_MEMORY_CASES: &[memory_probe::Case] = &[memory_probe::Case::WriteText, memory_probe::Case::WriteRodata, memory_probe::Case::ExecuteData, memory_probe::Case::RetiredAlias];\n".into()
    } else { selected.first().map_or_else(String::new, |(_, variant)| {
        format!("const SELECTED_MEMORY_CASE: memory_probe::Case = memory_probe::Case::{variant};\nconst SELECTED_MEMORY_CASES: &[memory_probe::Case] = &[SELECTED_MEMORY_CASE];\n")
    }) };
    let target = env::var("TARGET").unwrap();
    if env::var_os("CARGO_FEATURE_NATIVE_PRIMARY_IDLE").is_some() {
        assert!(target=="aarch64-unknown-none" && env::var_os("CARGO_FEATURE_TEST_SMP").is_none(),
            "primary idle requires the sole ARM CPU and retained bootstrap Runtime");
    }
    if env::var_os("CARGO_FEATURE_TEST_BROWSER_LOCAL_DESKTOP").is_some() {
        assert!(target=="x86_64-unknown-none" && env::var_os("CARGO_FEATURE_TEST_BROWSER_DESKTOP_MEDIA").is_some(), "local desktop requires the explicit x86 combined profile");
    }
    // The pinned ARM entry exports the legacy diagnostic observer; the
    // original x86 entry does not. Functional shell metadata is independent.
    println!("cargo:rustc-check-cfg=cfg(aluminos_entry_observer)");
    if browser && target == "aarch64-unknown-none" {
        println!("cargo:rustc-cfg=aluminos_entry_observer");
    }
    println!("cargo:rustc-check-cfg=cfg(aluminos_arm_cxx_lse)");
    println!("cargo:rustc-check-cfg=cfg(aluminos_current_resources)");
    if cxx {
        let input_variable = if browser { "ALUMINOS_BROWSER_INPUTS" } else { "ALUMINOS_CXX_INPUTS" };
        let inputs = PathBuf::from(env::var_os(input_variable)
            .expect("native image requires frozen archive inputs"));
        // Emitted only by the authenticated input freezer. Historical bundles
        // predate feature requirements and retain their ARMv8-A baseline.
        let isa_file = inputs.join("arm-isa.txt");
        println!("cargo:rerun-if-changed={}", isa_file.display());
        match fs::read_to_string(&isa_file) {
            Ok(isa) => {
                assert_eq!(target, "aarch64-unknown-none", "ARM ISA requirement on another target");
                match isa.as_str() {
                    "armv8-a\n" => {},
                    "armv8-a+lse\n" => println!("cargo:rustc-cfg=aluminos_arm_cxx_lse"),
                    _ => panic!("unsupported frozen ARM ISA requirement"),
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => panic!("read frozen ARM ISA requirement: {error}"),
        }
        let current_count = inputs.join("current-engine-count.txt");
        println!("cargo:rerun-if-changed={}", current_count.display());
        let current_resources = inputs.join("browser-resources.tar");
        if current_count.exists() {
            println!("cargo:rerun-if-changed={}", current_resources.display());
            if current_resources.exists() {
                let size = fs::metadata(&current_resources).expect("current resource metadata").len();
                assert!(size > 0 && size <= 8 * 1024 * 1024, "current resource archive bound");
                let retained = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("current-resources.tar");
                if retained.exists() { fs::remove_file(&retained).expect("replace current resources"); }
                fs::copy(&current_resources, retained).expect("retain authenticated current resources");
                println!("cargo:rustc-cfg=aluminos_current_resources");
            }
        }
        let archive_count = if current_count.exists() {
            assert_eq!(target, "x86_64-unknown-none", "current engine requires x86");
            let entry=inputs.join("current-engine-entry.txt");
            println!("cargo:rerun-if-changed={}",entry.display());
            let entry=fs::read_to_string(entry).expect("current entry kind");
            assert_eq!(entry,if browser {"browser\n"} else {"probe\n"},"current entry/image mismatch");
            if browser {
                let presentation=inputs.join("current-engine-presentation.txt");
                println!("cargo:rerun-if-changed={}",presentation.display());
                let presentation=fs::read_to_string(presentation).expect("current presentation kind");
                let gpu=env::var_os("CARGO_FEATURE_TEST_BROWSER_SHELL").is_some();
                assert_eq!(presentation,if gpu {"gpu\n"} else {"cpu\n"},"current presentation/image mismatch");
            }
            assert!(!browser || env::var_os("CARGO_FEATURE_TEST_BROWSER_SHELL").is_none(),"current shell integration is not ready");
            let count: usize = fs::read_to_string(&current_count).expect("current engine count").trim().parse().expect("numeric archive count");
            assert!((1..128).contains(&count), "current engine archive count bound");
            count
        } else if browser { 76 } else { 12 };
        let list = inputs.join("link-inputs.txt");
        let names = fs::read_to_string(&list).expect("native input list");
        let names: Vec<_> = names.lines().collect();
        assert_eq!(names.len(), archive_count + 1, "wrong native archive group and allocator bridge count");
        for name in &names {
            assert!(!name.is_empty() && !name.contains('/') && !name.contains('\\') && *name != "." && *name != "..", "invalid native input basename");
            assert!(inputs.join(name).is_file(), "missing native input");
            println!("cargo:rerun-if-changed={}", inputs.join(name).display());
        }
        assert!(names[..archive_count].iter().all(|name| name.ends_with(".a")));
        assert_eq!(names[archive_count], "allocator-bridge.o");
        if browser {
            for symbol in ["aluminos_browser_entry_v1_start", "aluminos_browser_entry_v1_navigate",
                "aluminos_browser_entry_v1_resize", "aluminos_browser_entry_v1_pump",
                "aluminos_browser_entry_v1_key", "aluminos_browser_entry_v1_pointer",
                "aluminos_browser_entry_v1_status", "aluminos_browser_entry_v1_close",
                "aluminos_libc_thread_enter_v1"] {
                println!("cargo:rustc-link-arg=--undefined={symbol}");
            }
            let resource = inputs.join("resources.tar");
            let metadata = fs::metadata(&resource).expect("frozen browser resource archive");
            assert!(metadata.len() > 0 && metadata.len() <= 8 * 1024 * 1024, "browser resource archive bound");
            let retained = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("browser-resources.tar");
            // copy preserves the frozen input's read-only mode. Rebuilds replace
            // our own prior output instead of trying to overwrite that inode.
            match fs::remove_file(&retained) {
                Ok(()) => {},
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                Err(error) => panic!("replace retained browser resource: {error}"),
            }
            fs::copy(&resource, &retained)
                .expect("retain browser resources in owned kernel image");
            println!("cargo:rerun-if-changed={}", resource.display());
        } else {
            println!("cargo:rustc-link-arg=--undefined=aluminos_native_entry_v1");
        }
        for symbol in ["aluminos_libc_tcb_layout_v1", "aluminos_libc_construct_tcb_v1", "aluminos_libc_publish_initial_tls_v1", "_ZN5mlibc9init_libcEv"] {
            println!("cargo:rustc-link-arg=--undefined={symbol}");
        }
        println!("cargo:rustc-link-arg=--no-undefined");
        if env::var_os("CARGO_FEATURE_TEST_BROWSER_AUDIO").is_some() {
            assert!(["aarch64-unknown-none","x86_64-unknown-none"].contains(&target.as_str()),"audio consumer requires an explicit supported target");
            if let Some(object)=env::var_os("ALUMINOS_AUDIO_PLATFORM_OBJECT") {
                let object=PathBuf::from(object);assert!(object.is_absolute() && object.is_file());
                println!("cargo:rustc-link-arg={}",object.display());
                println!("cargo:rerun-if-changed={}",object.display());
            } else {assert!(env::var("ALUMINOS_AUDIO_NEGATIVE").as_deref()==Ok("1"),"missing frozen native audio object");}
        }
        if env::var_os("CARGO_FEATURE_TEST_BROWSER_SHELL").is_some() {
            let shell_arch=match target.as_str() {
                "aarch64-unknown-none"=>"aarch64", "x86_64-unknown-none"=>"x86_64",
                _=>panic!("shell requires an admitted ARM or x86 native kernel target"),
            };
            if env::var_os("CARGO_FEATURE_TEST_BROWSER_SHELL_INPUT").is_some() {
                for flag in ["TEST_BROWSER_AUDIO","TEST_BROWSER_DERP","TEST_INPUT_LATENCY","TEST_PAGE_LOAD","TEST_BROWSER_SMP"] {
                    assert!(env::var_os(format!("CARGO_FEATURE_{flag}")).is_none(),"shell input is a separate finite diagnostic");
                }
            }
            let commands=env::var_os("ALUMINOS_SHELL_COMPILE_COMMANDS").expect("explicit read-only native closure commands required");
            let assets=env::var_os("ALUMINOS_SHELL_ASSETS").expect("explicit built EffectWeb assets required");
            println!("cargo:rerun-if-env-changed=ALUMINOS_SHELL_COMPILE_COMMANDS");
            println!("cargo:rerun-if-env-changed=ALUMINOS_SHELL_ASSETS");
            println!("cargo:rerun-if-changed={}",PathBuf::from(&commands).display());
            println!("cargo:rerun-if-changed={}",PathBuf::from(&assets).display());
            let output=PathBuf::from(env::var_os("OUT_DIR").unwrap());
            let sources=PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../personality/browser-shell");
            let mut shell_compiler=std::process::Command::new("python3");
            shell_compiler.arg(sources.join("compile.py")).arg(commands).arg(&output).arg("--target").arg(shell_arch);
            if env::var_os("CARGO_FEATURE_TEST_BROWSER_SHELL_INPUT").is_some() {shell_compiler.arg("--input-probe");}
            if env::var_os("CARGO_FEATURE_TEST_BROWSER_SKIA").is_some() {
                shell_compiler.arg("--gpu-surfaces");
                println!("cargo:rustc-link-arg={}",output.join("BackingStoreManager.o").display());
            }
            assert!(shell_compiler.status().expect("shell compile").success());
            let html=output.join("shell.html");
            assert!(std::process::Command::new("python3").arg(sources.join("bundle.py")).arg(assets).arg(&html).status().expect("shell bundle").success());
            println!("cargo:rustc-env=ALUMINOS_SHELL_HTML={}",html.display());
            for name in ["ShellView","Bindings","Embedding","NativeBridge","RenderingThread","Navigable","Parser","SkOpts","MemoryCache","Fetching","Heap","WeakMap","EventLoop","CSSParser","CSSHelpers","WindowOrWorkerGlobalScope","AudioMixingSink","FontPlugin","FontComputer","CellAllocator","Performance"] {println!("cargo:rustc-link-arg={}",output.join(format!("{name}.o")).display());}
            // Route only the existing AluminOS host notifications for UI-owned
            // clients. Ordinary NativeView dispatch forwards to each real symbol.
            for symbol in ["_ZN15AluminOSBrowser26notify_native_focus_changeERN3Web3DOM8DocumentE","_ZN15AluminOSBrowser28notify_native_control_changeERN3Web4HTML32FormAssociatedTextControlElementE"] {
                println!("cargo:rustc-link-arg=--wrap={symbol}");
            }
            // App language bindings are additive UI objects, kept separate from
            // the shell's identically named Bindings.o and immutable archives.
            let app_sources=sources.parent().unwrap().join("derp-desktop");
            let app_output=output.join("derp");
            assert!(std::process::Command::new("python3").arg(app_sources.join("compile.py"))
                .arg(env::var_os("ALUMINOS_SHELL_COMPILE_COMMANDS").unwrap()).arg(&app_output)
                .arg("--shell-header").arg(sources.join("Bindings.h"))
                .arg("--embedding-headers").arg(&sources).arg("--target").arg(shell_arch).status().expect("derp compile").success());
            for name in ["Bindings","RustHost","AppProfile","GuestEntry"] {println!("cargo:rustc-link-arg={}",app_output.join(format!("{name}.o")).display());}
            println!("cargo:rerun-if-changed={}",sources.display());
            println!("cargo:rerun-if-changed={}",sources.join("../../toolchains/cxx/x86-presentation/prepare.py").display());
            println!("cargo:rerun-if-changed={}",sources.join("../../toolchains/cxx/arm-browser/gc-enumeration/prepare.py").display());
            println!("cargo:rerun-if-changed={}",sources.join("../../toolchains/cxx/arm-browser/presentation-handoff/RenderingThread.cpp").display());
            println!("cargo:rerun-if-changed={}",app_sources.display());
        }
        println!("cargo:rustc-link-arg=--start-group");
        if current_count.exists() && env::var_os("CARGO_FEATURE_TEST_SKIA_NVIDIA").is_some() {
            for required in ["libAluminOSCurrentGPU.a", "libAluminOSCurrentCompositor.a", "libskia.a"] {
                assert!(names.contains(&required), "current GPU qualification requires {required}");
            }
        }
        if !current_count.exists() && (env::var_os("CARGO_FEATURE_TEST_SKIA_NVIDIA").is_some() || env::var_os("CARGO_FEATURE_TEST_BROWSER_SKIA").is_some()) {
            let work=PathBuf::from(env::var_os("ALUMINOS_MESA_WORK").expect("Skia native work"));
            let entry=if env::var_os("CARGO_FEATURE_TEST_BROWSER_SKIA").is_some() {"ladybird/NativeGpuWork.o"} else {"ladybird/skia_native_probe.o"};
            for name in [entry,"ladybird/PaintingSurface.o","ladybird/NativeSkiaBackend.o","libskia.a"] {
                let path=work.join("skia-vulkan").join(name);
                assert!(path.is_file());
                println!("cargo:rustc-link-arg={}",path.display());
                println!("cargo:rerun-if-changed={}",path.display());
            }
        }

        if !current_count.exists() && env::var_os("CARGO_FEATURE_TEST_SKIA_NVIDIA").is_some() {
            let work=PathBuf::from(env::var_os("ALUMINOS_MESA_WORK").unwrap()).join("skia-vulkan/ladybird");
            let list=work.join("libraries.txt");
            for name in fs::read_to_string(&list).expect("Gfx GPU probe dependencies").lines() {
                assert!(!name.contains('/') && name.starts_with("liblagom-") && name.ends_with(".a"));
                let path=work.join(name);
                println!("cargo:rustc-link-arg={}",path.display());
                println!("cargo:rerun-if-changed={}",path.display());
            }
            println!("cargo:rerun-if-changed={}",list.display());
        }
        for name in &names[..archive_count] {
            if env::var_os("CARGO_FEATURE_TEST_BROWSER_SKIA").is_some() && *name=="libskia-raster-fonts.a" {continue;}
            println!("cargo:rustc-link-arg={}", inputs.join(name).display());
        }
        println!("cargo:rustc-link-arg=--end-group");
        println!("cargo:rustc-link-arg={}", inputs.join(names[archive_count]).display());
        println!("cargo:rerun-if-changed={}", list.display());
    }
    println!("cargo:rerun-if-env-changed=ALUMINOS_AUDIO_PLATFORM_OBJECT");
    println!("cargo:rerun-if-env-changed=ALUMINOS_AUDIO_NEGATIVE");
    println!("cargo:rerun-if-env-changed=ALUMINOS_CXX_INPUTS");
    println!("cargo:rerun-if-env-changed=ALUMINOS_BROWSER_INPUTS");
    assert!(!threads || (target == "x86_64-unknown-none" && !input), "thread smoke is a separate x86-64 image");
    assert!(!network || ((!input || browser) && !threads), "network guest is separate from input/thread smokes");
    let (arch, board) = match target.as_str() {
        "aarch64-unknown-none" => ("aarch64", "qemu-virt"),
        "x86_64-unknown-none" => ("x86_64", "qemu-q35"),
        _ => panic!("kernel requires a supported freestanding target"),
    };
    let unwind_init = if arch == "x86_64" {
        "arch::unwind::init"
    } else {
        "|| {}"
    };
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .to_owned();
    let arch_file = root.join(format!("arch/{arch}/mod.rs"));
    let board_file = root.join(format!("board/{board}/mod.rs"));
    let name = if probe_enabled {
        format!("const BOOT_ARCH_NAME: &str = {arch:?};\n")
    } else {
        String::new()
    };
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("platform.rs"), format!(
        "#[path = {arch_file:?}] mod arch;\n#[path = {board_file:?}] mod board;\nconst DELIBERATE_FAILURE: bool = {deliberate_failure};\nconst COMPONENT_FATAL: bool = {component_fatal};\nconst DISPLAY_CASE: bool = {display};\nconst PREPARE_COMPONENT_UNWIND: unsafe fn() = {unwind_init};\n{selection}{name}"
    )).unwrap();
    println!(
        "cargo:rustc-link-arg=-T{}",
        root.join(format!("arch/{arch}/linker.ld")).display()
    );
    // Limine allocates the affine image at the maximum PT_LOAD alignment.
    // ARM PA/VA congruence permits verified 2 MiB bootstrap interiors while
    // retaining 4 KiB permission edges and the existing TLS template layout.
    let load_alignment = if arch == "aarch64" { 2 * 1024 * 1024 } else { 4096 };
    println!("cargo:rustc-link-arg=-zmax-page-size={load_alignment}");
    for dir in ["arch", "board"] {
        println!("cargo:rerun-if-changed={}", root.join(dir).display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}

/// Opt-in genuine copied frontend input. An absent bundle keeps native hosting
/// unavailable; no host backend URL is ever substituted for this input.
fn derp_assets(){
    let output=PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("derp-assets.rs");
    let names=["ALUMINOS_DERP_ASSETS","ALUMINOS_DERP_ASSET_MANIFEST","ALUMINOS_DERP_ASSET_SHA256"];
    for name in names{println!("cargo:rerun-if-env-changed={name}");}
    let values:Vec<_>=names.iter().map(|name|env::var_os(name)).collect();
    if values.iter().all(Option::is_none){
        fs::write(&output,"pub const MANIFEST_SHA256:&str=\"\";\npub const ASSETS:&[(&str,&str,&[u8])]=&[];\n").unwrap();
    }else{
        assert!(values.iter().all(Option::is_some),"native frontend requires assets, manifest and explicit SHA256 together");
        assert!(env::var_os("CARGO_FEATURE_TEST_BROWSER_SHELL").is_some(),"native derp assets require the existing desktop shell composition");
        let helper=PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../apps/derp/bundle.py");
        println!("cargo:rerun-if-changed={}",helper.display());
        for index in [0,1]{println!("cargo:rerun-if-changed={}",PathBuf::from(values[index].as_ref().unwrap()).display());}
        let mut command=std::process::Command::new("python3");
        command.arg("-B").arg(helper).arg("emit");
        for value in &values{command.arg(value.as_ref().unwrap());}
        assert!(command.arg(&output).status().expect("native frontend authentication").success(),"native frontend bundle rejected");
    }
    println!("cargo:rustc-env=ALUMINOS_DERP_ASSETS_TABLE={}",output.display());
}

/// Optional authenticated initial native Library files. Separate from frontend
/// assets; absent input preserves the empty native store. All three pins are
/// explicit and meaningful only with the genuine frontend composition.
fn derp_library(){
    let output=PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("derp-library.rs");
    let names=["ALUMINOS_DERP_LIBRARY","ALUMINOS_DERP_LIBRARY_MANIFEST","ALUMINOS_DERP_LIBRARY_SHA256"];
    for name in names{println!("cargo:rerun-if-env-changed={name}");}
    let values:Vec<_>=names.iter().map(|name|env::var_os(name)).collect();
    if values.iter().all(Option::is_none){
        fs::write(&output,"pub const MANIFEST_SHA256:&str=\"\";\npub const FILES:&[(&str,&[u8])]=&[];\n").unwrap();
    }else{
        assert!(values.iter().all(Option::is_some),"native library requires files, manifest and explicit SHA256 together");
        assert!(env::var_os("CARGO_FEATURE_TEST_BROWSER_SHELL").is_some()&&env::var_os("ALUMINOS_DERP_ASSETS").is_some(),"native library requires the explicit authenticated frontend composition");
        let helper=PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../apps/derp/bundle.py");
        println!("cargo:rerun-if-changed={}",helper.display());
        for index in [0,1]{println!("cargo:rerun-if-changed={}",PathBuf::from(values[index].as_ref().unwrap()).display());}
        let mut command=std::process::Command::new("python3");command.arg("-B").arg(helper).arg("emit").arg("--library");for value in &values{command.arg(value.as_ref().unwrap());}
        assert!(command.arg(&output).status().expect("native library authentication").success(),"native library bundle rejected");
    }
    println!("cargo:rustc-env=ALUMINOS_DERP_LIBRARY_TABLE={}",output.display());
}

fn nvidia_firmware() {
    if env::var_os("CARGO_FEATURE_TEST_NVIDIA").is_none() {return;}
    let directory=PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for (kind,pin) in [("booter_load","ad36e2044f76df6d0715031acb665c20cfcc70b0611748e41391b733a0d1db50"),
        ("booter_unload","8f68eb5bc034009f5b874aa0aa5da81ecc1fdad8e892c16afd862d78cf34fdc2"),
        ("gsp","a20100cafd5a85e22b3e13188339730c6ced94bd5f654984dd2ed274ed58d584"),
        ("ucodes","eed53d76248582d71c629e8b6230aee48ce673c91d782301c94e98ac6a6db7aa"),
        ("bootloader","82428f532240727e95bb3083fbaaba9b2cc7b937314323f2d546ce7245f27fad")] {
        let input=format!("{}/../target/nvidia/firmware/615.78.08/{kind}-615.78.08.bin",env::var("CARGO_MANIFEST_DIR").unwrap());
        println!("cargo:rerun-if-changed={input}");
        let bytes=fs::read(&input).expect("pinned NVIDIA 615.78.08 GA106 firmware input required");
        let output=directory.join(format!("nvidia-{}.bin",kind.replace('_',"-")));
        fs::write(&output,bytes).expect("retain NVIDIA firmware input");
        let hash=std::process::Command::new("sha256sum").arg(&output).output().expect("NVIDIA firmware hash");
        assert!(hash.status.success());
        assert_eq!(String::from_utf8(hash.stdout).unwrap().split_whitespace().next(),Some(pin),"NVIDIA firmware pin changed");
    }
    // Retain the binary's separate redistribution license with the build input.
    let license=format!("{}/../target/nvidia/firmware/615.78.08/LICENSE",env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed={license}");
    fs::copy(license,directory.join("LICENCE.nvidia")).expect("NVIDIA firmware license");
}
