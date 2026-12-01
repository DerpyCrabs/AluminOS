use std::{env, fs, path::PathBuf};
mod machine_composition;

pub(crate) fn optional_input_watch(path: &std::path::Path) -> &std::path::Path {
    // Cargo treats a missing watched file as dirty on every invocation. Watch
    // its existing parent until the optional marker appears instead.
    if path.exists() { path } else { path.parent().expect("input parent") }
}


fn main() {
    machine_composition::validate(
        &env::var("TARGET").expect("Cargo target"),
        env::vars().filter_map(|(name, _)| name.strip_prefix("CARGO_FEATURE_").map(str::to_owned)),
    ).unwrap_or_else(|error| panic!("{error}"));
    nvidia_firmware();
    intel_firmware();
    derp_assets();
    derp_library();
    let target = env::var("TARGET").unwrap();
    println!("cargo:rustc-check-cfg=cfg(aluminos_arm_cxx_lse)");
    println!("cargo:rustc-check-cfg=cfg(aluminos_current_resources)");
    {
        let inputs = PathBuf::from(env::var_os("ALUMINOS_BROWSER_INPUTS")
            .expect("native image requires frozen archive inputs"));
        // Emitted only by the authenticated input freezer. Historical bundles
        // predate feature requirements and retain their ARMv8-A baseline.
        let isa_file = inputs.join("arm-isa.txt");
        println!("cargo:rerun-if-changed={}", optional_input_watch(&isa_file).display());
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
        assert!(current_count.exists(), "browser requires authenticated current-engine inputs");
        let archive_count = if current_count.exists() {
            let architecture = inputs.join("current-engine-arch.txt");
            println!("cargo:rerun-if-changed={}", architecture.display());
            assert_eq!(fs::read_to_string(architecture).expect("current engine target ABI").trim(),
                       target.strip_suffix("-unknown-none").expect("bare-metal ABI"), "engine/kernel ABI mismatch");
            let entry=inputs.join("current-engine-entry.txt");
            println!("cargo:rerun-if-changed={}",entry.display());
            let entry=fs::read_to_string(entry).expect("current entry kind");
            assert_eq!(entry,"browser\n","current entry/image mismatch");
            {
                let presentation=inputs.join("current-engine-presentation.txt");
                println!("cargo:rerun-if-changed={}",presentation.display());
                let presentation=fs::read_to_string(presentation).expect("current presentation kind");
                assert!(matches!(presentation.as_str(),"gpu\n"|"cpu\n"),"unknown current presentation ABI");
            }
            let count: usize = fs::read_to_string(&current_count).expect("current engine count").trim().parse().expect("numeric archive count");
            assert!((1..128).contains(&count), "current engine archive count bound");
            count
        } else { 12 };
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
        assert!(names.contains(&"libAluminOSVkQuake.a"),"system package must contain vkQuake");
        println!("cargo:rustc-link-arg=--undefined=aluminos_vkquake_entry_v1");
        {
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
        }
        for symbol in ["aluminos_libc_tcb_layout_v1", "aluminos_libc_construct_tcb_v1", "aluminos_libc_publish_initial_tls_v1", "_ZN5mlibc9init_libcEv"] {
            println!("cargo:rustc-link-arg=--undefined={symbol}");
        }
        println!("cargo:rustc-link-arg=--no-undefined");
        {
            let assets=env::var_os("ALUMINOS_SHELL_ASSETS").expect("explicit built EffectWeb assets required");
            println!("cargo:rerun-if-env-changed=ALUMINOS_SHELL_ASSETS");
            println!("cargo:rerun-if-changed={}",PathBuf::from(&assets).display());
            let output=PathBuf::from(env::var_os("OUT_DIR").unwrap());
            let sources=PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../personality/browser-shell");
            let html=output.join("shell.html");
            assert!(std::process::Command::new("python3").arg(sources.join("bundle.py")).arg(assets).arg(&html).status().expect("shell bundle").success());
            println!("cargo:rustc-env=ALUMINOS_SHELL_HTML={}",html.display());
            assert!(current_count.exists(), "desktop requires the current Ladybird archive closure");

        }
        println!("cargo:rustc-link-arg=--start-group");
        if current_count.exists() {
            for required in ["libAluminOSCurrentGPU.a", "libAluminOSCurrentCompositor.a", "libskia.a"] {
                assert!(names.contains(&required), "current GPU qualification requires {required}");
            }
        }
        for name in &names[..archive_count] {
            println!("cargo:rustc-link-arg={}", inputs.join(name).display());
        }
        println!("cargo:rustc-link-arg=--end-group");
        println!("cargo:rustc-link-arg={}", inputs.join(names[archive_count]).display());
        println!("cargo:rerun-if-changed={}", list.display());
    }
    println!("cargo:rerun-if-env-changed=ALUMINOS_BROWSER_INPUTS");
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
    println!("cargo:rustc-env=ALUMINOS_ARCH_DIR={}",root.join("arch").join(arch).display());
    let arch_file = root.join(format!("arch/{arch}/mod.rs"));
    let board_file = root.join(format!("board/{board}/mod.rs"));
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("platform.rs"), format!(
        "#[path = {arch_file:?}] mod arch;\n#[path = {board_file:?}] mod board;\nconst PREPARE_COMPONENT_UNWIND: unsafe fn() = {unwind_init};\nconst BOOT_ARCH_NAME: &str = {arch:?};"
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
        assert!(env::var_os("ALUMINOS_DERP_ASSETS").is_some(),"native library requires the explicit authenticated frontend composition");
        let helper=PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../apps/derp/bundle.py");
        println!("cargo:rerun-if-changed={}",helper.display());
        for index in [0,1]{println!("cargo:rerun-if-changed={}",PathBuf::from(values[index].as_ref().unwrap()).display());}
        let mut command=std::process::Command::new("python3");command.arg("-B").arg(helper).arg("emit").arg("--library");for value in &values{command.arg(value.as_ref().unwrap());}
        assert!(command.arg(&output).status().expect("native library authentication").success(),"native library bundle rejected");
    }
    println!("cargo:rustc-env=ALUMINOS_DERP_LIBRARY_TABLE={}",output.display());
}

fn intel_firmware() {
    let root=PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("..");
    let script=root.join("scripts/prepare-intel-firmware.py");
    let cache=root.join("target/intel/firmware/70.53.0");
    let output=PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed={}",script.display());
    let status=std::process::Command::new("python3").arg(script)
        .arg("--cache").arg(&cache).arg("--output").arg(&output)
        .status().expect("prepare pinned Intel GuC firmware");
    assert!(status.success(),"Intel GuC firmware preparation failed");
    for name in ["mtl-guc-70.53.0.bin","LICENSE.i915","iwlwifi-bz-b0-gf-a0-100.ucode","iwlwifi-bz-b0-gf-a0.pnvm","LICENCE.iwlwifi_firmware"] {
        println!("cargo:rerun-if-changed={}",cache.join(name).display());
        println!("cargo:rerun-if-changed={}",output.join(name).display());
    }
}

fn nvidia_firmware() {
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
