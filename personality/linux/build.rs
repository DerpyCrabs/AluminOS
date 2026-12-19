use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const PACKAGES: &[&str] = &[
    "linux_elf_vm",
    "linux_proc_threads",
    "linux_fd_io",
    "linux_net_sockets",
    "linux_vm_space",
    "linux_vulkan",
    "linux_runtime_core",
    "linux_audio",
];

fn main() {
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    let triple = match target.as_str() {
        t if t == host => None,
        "x86_64-unknown-none" => Some("x86_64-unknown-none-elf"),
        "aarch64-unknown-none" => Some("aarch64-unknown-none-elf"),
        _ => panic!("unknown Linux build target {target}"),
    };

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    println!("cargo:rerun-if-changed={}", compiler.display());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rerun-if-changed=../../arch/x86_64/linux_vdso.S");
    println!("cargo:rerun-if-changed=../../arch/x86_64/linux_vdso.ld");
    let status = Command::new("clang")
        .args([
            "--target=x86_64-linux-gnu", "-nostdlib", "-shared", "-fuse-ld=lld",
            "-Wl,-T,../../arch/x86_64/linux_vdso.ld,-soname,linux-vdso.so.1,-s,--hash-style=sysv",
            "../../arch/x86_64/linux_vdso.S", "-o",
        ])
        .arg(out.join("vdso.so"))
        .status()
        .expect("assemble Linux clock");
    assert!(status.success());
    std::thread::scope(|scope| {
        for &name in PACKAGES {
            watch_sources(&Path::new("derpl").join(name));
            println!("cargo:rustc-link-lib=static={name}");
            let (compiler, out) = (&compiler, &out);
            scope.spawn(move || build_package(compiler, out, name, triple));
        }
    });
}

fn watch_sources(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            watch_sources(&path);
        } else if entry.file_name() == "derp.toml"
            || path.extension().is_some_and(|ext| ext == "derp")
        {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn build_package(compiler: &Path, out: &Path, name: &str, triple: Option<&str>) {
    let source = Path::new("derpl").join(name);
    let dir = out.join(format!("derpl-{name}"));
    fs::create_dir_all(&dir).expect("create DerpL build directory");
    let archive = out.join(format!("lib{name}.a"));
    let run = |cmd: &mut Command| {
        let status = cmd
            .status()
            .unwrap_or_else(|e| panic!("run {cmd:?} for {name}: {e}"));
        assert!(status.success(), "{name} command failed: {cmd:?}");
    };
    let derp = |args: &[&str], output: &Path| {
        run(Command::new(compiler)
            .current_dir(&source)
            .args(args)
            .arg("--target-dir")
            .arg(&dir)
            .arg("-o")
            .arg(output));
    };

    if let Some(triple) = triple {
        let c = dir.join(format!("{name}.c"));
        let object = dir.join(format!("{name}.o"));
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
        let mut code = fs::read_to_string(&c).expect("read DerpL C source");
        for symbol in ["aligned_alloc", "realloc", "free"] {
            code = code.replace(
                &format!(r#"DL_ASM_SYM("{symbol}")"#),
                &format!(r#"DL_ASM_SYM("derp_{symbol}")"#),
            );
        }
        fs::write(&c, code).expect("rewrite allocator symbols");
        let mut clang = Command::new("clang");
        clang
            .args(["-std=c23", "-O2", "-ffreestanding"])
            .arg(format!("--target={triple}"));
        if triple == "x86_64-unknown-none-elf" {
            clang.args(["-mcmodel=kernel", "-mno-red-zone", "-msse2"]);
        }
        run(clang
            .args(["-fno-stack-protector", "-c"])
            .arg(&c)
            .arg("-o")
            .arg(&object));
        if archive.exists() {
            fs::remove_file(&archive).expect("remove previous archive");
        }
        run(Command::new("ar").arg("rcs").arg(&archive).arg(&object));
    } else {
        derp(&["build", ".", "--lib", "--release"], &archive);
        run(Command::new("objcopy")
            .args([
                "--localize-symbol=dl_cli_argc",
                "--localize-symbol=dl_cli_argv",
            ])
            .arg(&archive));
    }

    derp(
        &["emit-rust-ffi", ".", "--module", "--freestanding"],
        &out.join(format!("{name}_ffi.rs")),
    );
}
