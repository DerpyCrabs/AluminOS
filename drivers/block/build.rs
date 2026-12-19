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
    let source = Path::new("derpl/block_sched");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let archive = out.join("libblock_sched.a");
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
        _ => panic!("unknown block_sched target {target}"),
    }

    let run = |args: &[&str], output: &Path| {
        let status = Command::new(&compiler)
            .current_dir(source)
            .args(args)
            .arg("--target-dir")
            .arg(out.join("derpl-block_sched"))
            .arg("-o")
            .arg(output)
            .status()
            .unwrap_or_else(|e| panic!("run {} for block_sched: {e}", compiler.display()));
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
            .expect("run objcopy on libblock_sched.a");
        assert!(
            status.success(),
            "failed to localize block_sched CLI symbols"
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
        &out.join("block_sched_ffi.rs"),
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=block_sched");
    build_cache(&compiler, &out, &target, &host);
}

fn build_cache(compiler: &Path, out: &Path, target: &str, host: &str) {
    let source = Path::new("derpl/block_cache");
    println!("cargo:rerun-if-changed={}", source.display());
    let dir = out.join("derpl-block_cache");
    fs::create_dir_all(&dir).expect("create block_cache build directory");
    let archive = out.join("libblock_cache.a");
    let run = |cmd: &mut Command| {
        let status = cmd.status().unwrap_or_else(|e| panic!("run {cmd:?}: {e}"));
        assert!(status.success(), "block_cache command failed: {cmd:?}");
    };
    let derp = |args: &[&str], output: &Path| {
        run(Command::new(compiler)
            .current_dir(source)
            .args(args)
            .arg("--target-dir")
            .arg(&dir)
            .arg("-o")
            .arg(output));
    };
    if target == host {
        derp(&["build", ".", "--lib", "--release"], &archive);
        run(Command::new("objcopy")
            .args([
                "--localize-symbol=dl_cli_argc",
                "--localize-symbol=dl_cli_argv",
            ])
            .arg(&archive));
    } else {
        let triple = match target {
            "x86_64-unknown-none" => "x86_64-unknown-none-elf",
            "aarch64-unknown-none" => "aarch64-unknown-none-elf",
            _ => panic!("unknown block_cache target {target}"),
        };
        let c = dir.join("block_cache.c");
        let object = dir.join("block_cache.o");
        derp(
            &[
                "build",
                ".",
                "--freestanding",
                "--target",
                triple,
                "--emit-c",
            ],
            &c,
        );
        let patched = fs::read_to_string(&c)
            .unwrap()
            .replace("DL_ASM_SYM(\"aligned_alloc\")", "DL_ASM_SYM(\"derp_aligned_alloc\")")
            .replace("DL_ASM_SYM(\"realloc\")", "DL_ASM_SYM(\"derp_realloc\")")
            .replace("DL_ASM_SYM(\"free\")", "DL_ASM_SYM(\"derp_free\")");
        fs::write(&c, patched).unwrap();
        let mut clang = Command::new("clang");
        clang
            .args(["-std=c23", "-O2", "-ffreestanding"])
            .arg(format!("--target={triple}"));
        if target == "x86_64-unknown-none" {
            clang.args(["-mcmodel=kernel", "-mno-red-zone", "-msse2"]);
        }
        run(clang
            .args(["-fno-stack-protector", "-c"])
            .arg(&c)
            .arg("-o")
            .arg(&object));
        if let Err(e) = fs::remove_file(&archive) {
            assert_eq!(
                e.kind(),
                std::io::ErrorKind::NotFound,
                "remove {}: {e}",
                archive.display()
            );
        }
        run(Command::new("ar").arg("rcs").arg(&archive).arg(&object));
    }
    derp(
        &["emit-rust-ffi", ".", "--module", "--freestanding"],
        &out.join("block_cache_ffi.rs"),
    );
    println!("cargo:rustc-link-lib=static=block_cache");
}
