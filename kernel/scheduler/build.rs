use std::{env, fs, path::{Path, PathBuf}, process::Command};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let target = env::var("TARGET").unwrap();
    // Match the kernel's generated platform module pattern. Hosted builds are
    // state-model tests only: they must never execute privileged switching.
    let backend = match target.as_str() {
        "x86_64-unknown-none" => root.join("../../arch/x86_64/context.rs"),
        "aarch64-unknown-none" => root.join("../../arch/aarch64/context.rs"),
        host if host == env::var("HOST").unwrap() => root.join("src/model_context.rs"),
        _ => panic!("unsupported scheduler target: {target}"),
    };
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("backend.rs"),
        format!("#[path = {backend:?}] pub mod context;\n"),
    ).unwrap();
    println!("cargo:rerun-if-changed={}", backend.display());
    println!("cargo:rerun-if-changed=build.rs");
    build_core(&target);
}

fn build_core(target: &str) {
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });
    let source = Path::new("derpl/scheduler_core");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let archive = out.join("libscheduler_core.a");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    println!("cargo:rerun-if-changed={}", compiler.display());
    println!("cargo:rerun-if-changed={}", source.display());

    let host = env::var("HOST").unwrap();
    let mut build = vec!["build", ".", "--lib", "--release"];
    match target {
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
        _ => panic!("unknown scheduler_core target {target}"),
    }

    let run = |args: &[&str], output: &Path| {
        let status = Command::new(&compiler)
            .current_dir(source)
            .args(args)
            .arg("--target-dir")
            .arg(out.join("derpl-scheduler_core"))
            .arg("-o")
            .arg(output)
            .status()
            .unwrap_or_else(|e| panic!("run {} for scheduler_core: {e}", compiler.display()));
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
            .expect("run objcopy on libscheduler_core.a");
        assert!(
            status.success(),
            "failed to localize scheduler_core CLI symbols"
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
        &out.join("scheduler_core_ffi.rs"),
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=scheduler_core");
}
