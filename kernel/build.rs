use std::{env, fs, path::PathBuf};
mod machine_composition;

fn main() {
    println!("cargo:rustc-link-arg=--wrap=aluminos_desktop_nvk_backing");
    println!("cargo:rustc-link-arg=--wrap=aluminos_anv_memory_allocate");
    machine_composition::validate(
        &env::var("TARGET").expect("Cargo target"),
        env::vars().filter_map(|(name, _)| name.strip_prefix("CARGO_FEATURE_").map(str::to_owned)),
    ).unwrap_or_else(|error| panic!("{error}"));
    nvidia_firmware();
    intel_firmware();
    let target = env::var("TARGET").unwrap();
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .to_owned();
    println!("cargo:rustc-check-cfg=cfg(aluminos_arm_cxx_lse)");
    println!("cargo:rerun-if-env-changed=ALUMINOS_SDK_DIR");
    let sdk = env::var_os("ALUMINOS_SDK_DIR").map(PathBuf::from)
        .unwrap_or_else(|| root.join("target/current-sdk"));
    let abi = target.strip_suffix("-unknown-none").expect("kernel ABI");
    let lib = sdk.join("sysroots").join(abi).join("usr/lib");
    let runtime = sdk.join("build").join(format!("{abi}-desktop"));
    for symbol in ["aluminos_libc_tcb_layout_v1", "aluminos_libc_construct_tcb_v1",
                   "aluminos_libc_publish_initial_tls_v1", "aluminos_libc_thread_enter_v1",
                   "_ZN5mlibc9init_libcEv"] {
        println!("cargo:rustc-link-arg=--undefined={symbol}");
    }
    println!("cargo:rustc-link-arg=--no-undefined");
    derpl_libs(&root, &target);
    let link = |path: PathBuf| {
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rustc-link-arg={}", path.display());
    };
    println!("cargo:rustc-link-arg=--start-group");
    link(runtime.join("libdesktop.a"));
    for name in ["expat", "freetype", "harfbuzz", "webp", "png16", "z", "sqlite3", "c++", "c++abi"] {
        link(lib.join(format!("lib{name}.a")));
    }
    link(runtime.join("libc.a"));
    link(lib.join(format!("aluminos/libclang_rt.builtins-{abi}.a")));
    link(runtime.join("allocator-bridge.o"));
    println!("cargo:rustc-link-arg=--end-group");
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
    for name in ["mtl-guc-70.53.0.bin","ptl-guc-70.83.0.bin","xe3lpd-dmc-2.36.bin","LICENSE.i915","iwlwifi-bz-b0-gf-a0-100.ucode","iwlwifi-bz-b0-gf-a0.pnvm","iwlwifi-sc-a0-wh-b0-101.ucode","LICENCE.iwlwifi_firmware"] {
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

fn find_derp_compiler() -> PathBuf {
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    if let Some(explicit) = env::var_os("ALUMINOS_DERPL_BIN") {
        let path = PathBuf::from(explicit);
        assert!(path.is_file(), "ALUMINOS_DERPL_BIN does not exist: {}", path.display());
        return path;
    }
    if let Some(home) = env::var_os("HOME") {
        let candidate = PathBuf::from(home).join("Projects/DerpL/bin/derp");
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("DerpL compiler not found: set ALUMINOS_DERPL_BIN or install ~/Projects/DerpL/bin/derp");
}

fn watch_derpl_tree(dir: &std::path::Path) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read DerpL dir {}: {e}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "compile_fail") {
                continue;
            }
            watch_derpl_tree(&path);
        } else if path.file_name().is_some_and(|n| n == "derp.toml")
            || path.extension().is_some_and(|ext| ext == "derp")
        {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn build_derpl_crate(
    derp: &std::path::Path,
    root: &std::path::Path,
    out_dir: &std::path::Path,
    derp_target: &str,
    no_alloc: bool,
    name: &str,
    rel_dir: &str,
) {
    let pkg_dir = root.join(rel_dir);
    let cache_dir = out_dir.join(format!("derpl-{name}"));
    let archive = out_dir.join(format!("lib{name}.a"));
    let source = cache_dir.join(format!("{name}.c"));
    let x86 = derp_target == "x86_64-unknown-none-elf";
    let mut build = std::process::Command::new(derp);
    build.current_dir(&pkg_dir).args(["build", ".", "--freestanding"]);
    if no_alloc {
        build.args(["--lib", "--release", "--target", derp_target, "--no-alloc"])
            .args(x86.then_some("--no-sse"));
    } else {
        fs::create_dir_all(&cache_dir).expect("create DerpL build directory");
        build.args(["--target", derp_target, "--emit-c"]);
    }
    build.arg("--target-dir").arg(&cache_dir).arg("-o").arg(if no_alloc { &archive } else { &source });
    let status = build.status().unwrap_or_else(|e| panic!("invoke DerpL compiler for {name}: {e}"));
    assert!(status.success(), "DerpL build failed for {name}");
    if !no_alloc {
        let patched = fs::read_to_string(&source)
            .expect("read emitted DerpL C source")
            .replace("DL_ASM_SYM(\"aligned_alloc\")", "DL_ASM_SYM(\"derp_aligned_alloc\")")
            .replace("DL_ASM_SYM(\"realloc\")", "DL_ASM_SYM(\"derp_realloc\")")
            .replace("DL_ASM_SYM(\"free\")", "DL_ASM_SYM(\"derp_free\")");
        fs::write(&source, patched).expect("rewrite DerpL allocator symbols");
        let object = cache_dir.join(format!("{name}.o"));
        let status = std::process::Command::new("clang")
            .args(["-std=c23", "-O2", "-ffreestanding"])
            .arg(format!("--target={derp_target}"))
            .args(if x86 { &["-mcmodel=kernel", "-mno-red-zone", "-msse2"][..] } else { &[][..] })
            .args(["-fno-stack-protector", "-c"]).arg(&source).arg("-o").arg(&object)
            .status().unwrap_or_else(|e| panic!("invoke clang for {name}: {e}"));
        assert!(status.success(), "clang failed for {name}");
        if let Err(e) = fs::remove_file(&archive) {
            assert_eq!(e.kind(), std::io::ErrorKind::NotFound, "remove {}: {e}", archive.display());
        }
        let status = std::process::Command::new("ar")
            .arg("rcs").arg(&archive).arg(&object)
            .status().unwrap_or_else(|e| panic!("invoke ar for {name}: {e}"));
        assert!(status.success(), "ar failed for {name}");
    }

    let out_ffi = out_dir.join(format!("{name}_ffi.rs"));
    let ffi_status = std::process::Command::new(derp)
        .current_dir(&pkg_dir)
        .args(["emit-rust-ffi", ".", "--module", "--freestanding"])
        .args(no_alloc.then_some("--no-alloc"))
        .arg("--target-dir")
        .arg(&cache_dir)
        .arg("-o")
        .arg(&out_ffi)
        .status()
        .unwrap_or_else(|e| panic!("invoke DerpL emit-rust-ffi for {name}: {e}"));
    assert!(ffi_status.success(), "DerpL emit-rust-ffi failed for {name}");
}

const DERPL_CRATES: &[(&str, &str)] = &[
    ("thread_lifecycle", "kernel/scheduler/derpl/thread_lifecycle"),
    ("scheduler_sync", "kernel/scheduler/derpl/scheduler_sync"),
    ("smp_homes", "services/executor/derpl/smp_homes"),
    ("va_folio", "kernel/memory/derpl/va_folio"),
    ("boot_tables", "kernel/memory/derpl/boot_tables"),
    ("kernel_heap", "kernel/memory/derpl/kernel_heap"),
    ("dma_leases", "kernel/memory/derpl/dma_leases"),
    ("mem_frames", "kernel/memory/derpl/mem_frames"),
    ("page_cache", "services/filesystem/derpl/page_cache"),
    ("vfs_journal", "services/ext4/derpl/vfs_journal"),
    ("ext4_extent", "services/ext4/derpl/ext4_extent"),
    ("tcp_state", "services/network/derpl/tcp_state"),
    ("pci_bus", "drivers/pci/derpl/pci_bus"),
    ("audio_mixer", "drivers/audio/derpl/audio_mixer"),
    ("dma_rings", "drivers/nvme/derpl/dma_rings"),
    ("wifi_station", "drivers/iwlwifi/derpl/wifi_station"),
    ("usb_xhci", "drivers/usb/derpl/usb_xhci"),
    ("gpu_fence", "drivers/display/derpl/gpu_fence"),
    ("intel_mem", "kernel/src/intel/derpl/intel_mem"),
    ("intel_dp_aux", "kernel/src/intel/derpl/intel_dp_aux"),
    ("intel_display_ctrl", "kernel/src/intel/derpl/intel_display_ctrl"),
    ("intel_gpu_exec", "kernel/src/intel/derpl/intel_gpu_exec"),
    ("nvidia_channel", "kernel/src/nvidia/derpl/nvidia_channel"),
    ("nvidia_gpu_ctrl", "kernel/src/nvidia/derpl/nvidia_gpu_ctrl"),
    ("eco_core", "ui/desktop/derpl/eco_core"),
    ("browser_session", "ui/desktop/derpl/browser_session"),
    ("desktop_window", "ui/desktop/derpl/desktop_window"),
    ("input_router", "ui/desktop/derpl/input_router"),
    ("linux_proc_fds", "personality/linux/derpl/linux_proc_fds"),
    ("win64_net_io", "personality/win64/derpl/win64_net_io"),
    ("win64_pipes", "personality/win64/derpl/win64_pipes"),
    ("win64_window", "personality/win64/derpl/win64_window"),
    ("win64_audio_ring", "personality/win64/derpl/win64_audio_ring"),
    ("win64_sync_objects", "personality/win64/derpl/win64_sync_objects"),
    ("win64_jobs", "personality/win64/derpl/win64_jobs"),
    ("win64_registry", "personality/win64/derpl/win64_registry"),
    ("win64_heap_slab", "personality/win64/derpl/win64_heap_slab"),
    ("win64_tls_fls", "personality/win64/derpl/win64_tls_fls"),
    ("win64_user_objects", "personality/win64/derpl/win64_user_objects"),
    ("win64_sync_timers", "personality/win64/derpl/win64_sync_timers"),
    ("win64_scm", "personality/win64/derpl/win64_scm"),
    ("win64_thread_suspend", "personality/win64/derpl/win64_thread_suspend"),
    ("win64_dir_scan", "personality/win64/derpl/win64_dir_scan"),
];

const DERPL_ALLOC_CRATES: &[(&str, &str)] = &[
    ("derp_ecosystem", "ui/desktop/derpl/derp_ecosystem"),
    ("win64_security", "personality/win64/derpl/win64_security"),
    ("win64_winhttp", "personality/win64/derpl/win64_winhttp"),
    ("win64_gdi", "personality/win64/derpl/win64_gdi"),
    ("win64_crypto", "personality/win64/derpl/win64_crypto"),
    ("win64_dwrite", "personality/win64/derpl/win64_dwrite"),
    ("win64_crt_locale", "personality/win64/derpl/win64_crt_locale"),
    ("linux_tmpfs", "personality/linux/derpl/linux_tmpfs"),
];

fn derpl_libs(root: &std::path::Path, target: &str) {
    let derp = find_derp_compiler();
    println!("cargo:rerun-if-changed={}", derp.display());
    let derp_target = match target {
        "x86_64-unknown-none" => "x86_64-unknown-none-elf",
        "aarch64-unknown-none" => "aarch64-unknown-none-elf",
        _ => panic!("unsupported target for DerpL freestanding build: {target}"),
    };
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    watch_derpl_tree(&root.join("kernel/memory/derpl/chunked_slab"));
    watch_derpl_tree(&root.join("ui/desktop/derpl/rune"));
    watch_derpl_tree(&root.join("ui/desktop/derpl/rune_deps"));
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    std::thread::scope(|s| {
        for (crates, no_alloc) in [(DERPL_CRATES, true), (DERPL_ALLOC_CRATES, false)] {
            for &(name, rel_dir) in crates {
                watch_derpl_tree(&root.join(rel_dir));
                let derp = &derp;
                let out_dir = &out_dir;
                s.spawn(move || build_derpl_crate(derp, root, out_dir, derp_target, no_alloc, name, rel_dir));
                println!("cargo:rustc-link-lib=static={name}");
            }
        }
    });
}
