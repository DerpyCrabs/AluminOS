use std::{env, path::PathBuf, process::Command};
fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let work = root.join("target/ext4-port");
    let native = root.join("toolchains/ext4");
    println!("cargo:rerun-if-changed={}", native.join("prepared.py").display());
    println!("cargo:rerun-if-changed={}", work.join("prepared.json").display());
    let verified = Command::new("python3").arg(native.join("prepared.py")).arg(&root).output().expect("ext4 preparation verifier");
    assert!(verified.status.success(), "{}", String::from_utf8_lossy(&verified.stderr));
    print!("{}", String::from_utf8(verified.stdout).expect("ext4 dependency paths"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap();
    let clang_target = match target.as_str() {
        "aarch64-unknown-none" => "aarch64-none-elf",
        "x86_64-unknown-none" => "x86_64-none-elf",
        _ => &target,
    };
    for dir in [&native, &work] {
        for entry in std::fs::read_dir(dir).expect("run scripts/remote.sh ext4-check to prepare pinned Linux sources") {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "h" || e == "c") {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    let mut objects = Vec::new();
    for source in [work.join("metadata.c"), native.join("metadata_entry.c"), native.join("inode_entry.c"), native.join("extent_entry.c"), native.join("journal_entry.c"), native.join("directory_entry.c"), native.join("recovery_entry.c"), native.join("scan_entry.c"), native.join("writer_entry.c")] {
        assert!(source.is_file(), "missing pinned ext4 source preparation");
        let object = out.join(source.file_stem().unwrap()).with_extension("o");
        let mut compiler = Command::new("clang");
        if target == "x86_64-unknown-none" { compiler.args(["-mno-red-zone", "-mcmodel=kernel", "-mgeneral-regs-only"]); }
        if target == "aarch64-unknown-none" { compiler.arg("-mgeneral-regs-only"); }
        compiler.arg(if env::var("CARGO_CFG_TARGET_OS").as_deref()==Ok("none") {"-fno-pic"} else {"-fPIC"});
        let status = compiler.arg(format!("--target={clang_target}"))
            .args(["-std=c11", "-O2", "-ffreestanding", "-fno-stack-protector", "-Wall", "-Wextra", "-Werror"])
            .arg("-I").arg(&native).arg("-I").arg(&work)
            .arg("-c").arg(&source).arg("-o").arg(&object).status().unwrap();
        assert!(status.success(), "ext4 native compilation failed");
        objects.push(object);
    }
    let archive = out.join("libaluminos_ext4_native.a");
    let _ = std::fs::remove_file(&archive);
    assert!(Command::new("llvm-ar").arg("crs").arg(&archive).args(objects).status().unwrap().success());
    println!("cargo:rustc-link-search=native={}",out.display());
    println!("cargo:rustc-link-lib=static=aluminos_ext4_native");
    build_mux(&out, &target);
}

fn build_mux(out: &std::path::Path, target: &str) {
    use std::{fs, path::Path};
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });
    let host = env::var("HOST").unwrap();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    println!("cargo:rerun-if-changed={}", compiler.display());
    let source = Path::new("derpl/ext4_mux");
    println!("cargo:rerun-if-changed={}", source.display());
    let dir = out.join("derpl-ext4_mux");
    fs::create_dir_all(&dir).expect("create ext4_mux build directory");
    let archive = out.join("libext4_mux.a");
    let run = |cmd: &mut Command| {
        let status = cmd.status().unwrap_or_else(|e| panic!("run {cmd:?}: {e}"));
        assert!(status.success(), "ext4_mux command failed: {cmd:?}");
    };
    let derp = |args: &[&str], output: &Path| {
        run(Command::new(&compiler)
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
            _ => panic!("unknown ext4_mux target {target}"),
        };
        let c = dir.join("ext4_mux.c");
        let object = dir.join("ext4_mux.o");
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
        &out.join("ext4_mux_ffi.rs"),
    );
    println!("cargo:rustc-link-lib=static=ext4_mux");
}
