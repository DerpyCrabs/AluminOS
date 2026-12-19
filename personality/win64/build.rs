use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const PACKAGES: &[&str] = &[
    "win64_abi_dispatch",
    "win64_pe_loader",
    "win64_vm_memory",
    "win64_process_sync",
    "win64_fs_sysinfo",
    "win64_winsock_net",
    "win64_window_desktop",
    "win64_audio_wasapi",
    "win64_registry_store",
    "win64_nsis_installer",
    "win64_runtime_core",
    "win64_api_tables",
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
        _ => panic!("unknown Win64 build target {target}"),
    };

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    println!("cargo:rerun-if-changed={}", compiler.display());
    println!("cargo:rustc-link-search=native={}", out.display());
    std::thread::scope(|scope| {
        for &name in PACKAGES {
            println!("cargo:rerun-if-changed=derpl/{name}");
            println!("cargo:rustc-link-lib=static={name}");
            let (compiler, out) = (&compiler, &out);
            scope.spawn(move || build_package(compiler, out, name, triple));
        }
    });
}

fn build_package(compiler: &Path, out: &Path, name: &str, triple: Option<&str>) {
    let source = Path::new("derpl").join(name);
    let dir = out.join(format!("derpl-{name}"));
    fs::create_dir_all(&dir).expect("create DerpL build directory");
    let archive = out.join(format!("lib{name}.a"));
    let no_alloc = name == "win64_abi_dispatch";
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
        let mut args = vec!["build", ".", "--freestanding"];
        if no_alloc {
            args.push("--no-alloc");
        }
        args.extend(["--target", triple, "--emit-c"]);
        derp(&args, &c);
        if !no_alloc {
            let mut code = fs::read_to_string(&c).expect("read DerpL C source");
            for symbol in ["aligned_alloc", "realloc", "free"] {
                code = code.replace(
                    &format!(r#"DL_ASM_SYM("{symbol}")"#),
                    &format!(r#"DL_ASM_SYM("derp_{symbol}")"#),
                );
            }
            fs::write(&c, code).expect("rewrite allocator symbols");
        }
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

    let mut ffi = vec!["emit-rust-ffi", ".", "--module", "--freestanding"];
    if no_alloc {
        ffi.push("--no-alloc");
    }
    let bindings = out.join(format!("{name}_ffi.rs"));
    derp(&ffi, &bindings);

    // Keep the raw ABI and qualified descriptor functions private. The public
    // slice adapters and the compiler's safe declarations remain unchanged.
    let generated = fs::read_to_string(&bindings).expect("read Win64 bindings");
    let mut code = String::with_capacity(generated.len());
    for line in generated.split_inclusive('\n') {
        if let Some(item) = line.strip_prefix("pub ")
            && (item.starts_with("mod raw {") || item.split_whitespace().nth(1) == Some("fn"))
        {
            code.push_str(item);
        } else {
            code.push_str(line);
        }
    }
    fs::write(bindings, code).expect("write Win64 bindings");
}
