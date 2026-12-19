use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    println!("cargo:rerun-if-changed={}", compiler.display());
    let source = Path::new("derpl/interaction_ime");
    println!("cargo:rerun-if-changed={}", source.display());
    let dir = out.join("derpl-interaction_ime");
    fs::create_dir_all(&dir).expect("create interaction_ime build directory");
    let archive = out.join("libinteraction_ime.a");
    let run = |cmd: &mut Command| {
        let status = cmd.status().unwrap_or_else(|e| panic!("run {cmd:?}: {e}"));
        assert!(status.success(), "interaction_ime command failed: {cmd:?}");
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
        let triple = match target.as_str() {
            "x86_64-unknown-none" => "x86_64-unknown-none-elf",
            "aarch64-unknown-none" => "aarch64-unknown-none-elf",
            _ => panic!("unknown interaction_ime target {target}"),
        };
        let c = dir.join("interaction_ime.c");
        let object = dir.join("interaction_ime.o");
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
            .replace(
                "DL_ASM_SYM(\"aligned_alloc\")",
                "DL_ASM_SYM(\"derp_aligned_alloc\")",
            )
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
        &out.join("interaction_ime_ffi.rs"),
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=interaction_ime");
}
