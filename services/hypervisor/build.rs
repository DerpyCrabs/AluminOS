use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn watch_sources(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            watch_sources(&path);
        } else if path.ends_with("derp.toml") || path.extension().is_some_and(|ext| ext == "derp") {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn main() {
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });
    let source = Path::new("derpl/hypervisor_core");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let archive = out.join("libhypervisor_core.a");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    println!("cargo:rerun-if-changed={}", compiler.display());
    watch_sources(source);

    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    let mut build = vec!["build", ".", "--lib", "--release"];
    match target.as_str() {
        "x86_64-unknown-none" => build.extend([
            "--freestanding",
            "--no-alloc",
            "--no-sse",
            "--target",
            "x86_64-unknown-none-elf",
        ]),
        "aarch64-unknown-none" => build.extend([
            "--freestanding",
            "--no-alloc",
            "--target",
            "aarch64-unknown-none-elf",
        ]),
        _ if target == host => {}
        _ => panic!("unknown hypervisor_core target {target}"),
    }

    let run = |args: &[&str], output: &Path| {
        let status = Command::new(&compiler)
            .current_dir(source)
            .args(args)
            .arg("--target-dir")
            .arg(out.join("derpl-hypervisor_core"))
            .arg("-o")
            .arg(output)
            .status()
            .unwrap_or_else(|e| panic!("run {} for hypervisor_core: {e}", compiler.display()));
        assert!(status.success(), "failed to build {}", output.display());
    };
    run(&build, &archive);
    if target == host {
        let status = Command::new("objcopy")
            .args([
                "--localize-symbol=dl_cli_argc",
                "--localize-symbol=dl_cli_argv",
            ])
            .arg(&archive)
            .status()
            .expect("run objcopy on libhypervisor_core.a");
        assert!(
            status.success(),
            "failed to localize hypervisor_core CLI symbols"
        );
    }
    run(
        &[
            "emit-rust-ffi",
            ".",
            "--module",
            "--freestanding",
            "--no-alloc",
        ],
        &out.join("hypervisor_core_ffi.rs"),
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=hypervisor_core");
}
