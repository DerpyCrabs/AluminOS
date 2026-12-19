use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[allow(dead_code)]
#[path = "../browser-input/build.rs"]
mod browser_input;

fn localize_cli_symbols(archive: &Path) {
    let status = Command::new("objcopy")
        .args([
            "--localize-symbol=dl_cli_argc",
            "--localize-symbol=dl_cli_argv",
        ])
        .arg(archive)
        .status()
        .unwrap_or_else(|e| panic!("run objcopy on {}: {e}", archive.display()));
    assert!(
        status.success(),
        "failed to localize CLI symbols in {}",
        archive.display()
    );
}

fn build_bridge_module(root: &Path, out: &Path, name: &str, rel_dir: &str) {
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });
    let source = root.join(rel_dir);
    let bridge = root.join("kernel/src/derpl_bridge.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    for path in [&compiler, &source, &bridge] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let archive = format!("lib{name}.a");
    let ffi = format!("{name}_ffi.rs");
    for (args, file) in [
        (&["build", ".", "--lib", "--release"][..], archive.as_str()),
        (
            &["emit-rust-ffi", ".", "--module", "--freestanding", "--no-alloc"][..],
            ffi.as_str(),
        ),
    ] {
        let status = Command::new(&compiler)
            .current_dir(&source)
            .args(args)
            .arg("--target-dir")
            .arg(out.join(format!("derpl-{name}")))
            .arg("-o")
            .arg(out.join(file))
            .status()
            .unwrap_or_else(|e| panic!("run DerpL for {name}: {e}"));
        assert!(status.success(), "failed to build {file}");
    }
    localize_cli_symbols(&out.join(&archive));
    let ffi_path = out.join(&ffi);
    let ffi_text = fs::read_to_string(&ffi_path).unwrap().replace(
        "unsafe extern \"C\" {",
        &format!("#[link(name = \"{name}\", kind = \"static\")]\nunsafe extern \"C\" {{"),
    );
    fs::write(&ffi_path, ffi_text).unwrap();
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static={name}");

    let text = fs::read_to_string(bridge).unwrap();
    let header = format!("pub(crate) mod {name} {{");
    let (_, rest) = text.split_once(&header).unwrap();
    let (body, _) = rest.split_once("\n}").unwrap();
    let exported = format!(
        "#[allow(dead_code)]\npub mod {name} {{{}\n}}\n",
        body.replace("pub(crate)", "pub")
    );
    fs::write(out.join(format!("{name}_bridge.rs")), exported).unwrap();
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    browser_input::build_router(&root, &out);
    localize_cli_symbols(&out.join("libinput_router.a"));
    build_bridge_module(&root, &out, "pci_bus", "drivers/pci/derpl/pci_bus");
    build_bridge_module(&root, &out, "boot_tables", "kernel/memory/derpl/boot_tables");
    build_bridge_module(&root, &out, "kernel_heap", "kernel/memory/derpl/kernel_heap");
    build_bridge_module(&root, &out, "audio_mixer", "drivers/audio/derpl/audio_mixer");
    build_bridge_module(&root, &out, "intel_dp_aux", "kernel/src/intel/derpl/intel_dp_aux");
    build_bridge_module(&root, &out, "intel_display_ctrl", "kernel/src/intel/derpl/intel_display_ctrl");
    build_bridge_module(&root, &out, "intel_gpu_exec", "kernel/src/intel/derpl/intel_gpu_exec");
    build_bridge_module(&root, &out, "nvidia_gpu_ctrl", "kernel/src/nvidia/derpl/nvidia_gpu_ctrl");
}
