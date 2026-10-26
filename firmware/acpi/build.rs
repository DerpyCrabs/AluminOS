use std::{env, path::PathBuf, process::Command};

fn run(command: &mut Command) {
    let status = command.status().expect("could not launch C toolchain");
    assert!(status.success(), "C toolchain failed: {command:?}");
}
fn main() {
    println!("cargo:rerun-if-changed=vendor/uacpi");
    println!("cargo:rerun-if-changed=bridge.c");
    println!("cargo:rerun-if-env-changed=CLANG");
    println!("cargo:rerun-if-env-changed=LLVM_AR");
    let target = env::var("TARGET").unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let compiler = env::var("CLANG").unwrap_or_else(|_| "clang".into());
    let archiver = env::var("LLVM_AR").unwrap_or_else(|_| "llvm-ar".into());
    let clang_target = match target.as_str() {
        "aarch64-unknown-none" => "aarch64-none-elf",
        "x86_64-unknown-none" => "x86_64-none-elf",
        host if host == env::var("HOST").unwrap() => host,
        _ => panic!("unsupported ACPI C target: {target}"),
    };
    let mut objects = Vec::new();
    // The other upstream translation units are compiled out in barebones mode.
    for source in [
        "bridge.c",
        "vendor/uacpi/source/tables.c",
        "vendor/uacpi/source/uacpi.c",
        "vendor/uacpi/source/types.c",
        "vendor/uacpi/source/stdlib.c",
        "vendor/uacpi/source/utilities.c",
    ] {
        let object = out.join(format!("{}.o", source.replace('/', "_")));
        let mut cmd = Command::new(&compiler);
        cmd.arg(format!("--target={clang_target}"))
            .args([
                "-std=c11",
                "-O2",
                "-ffreestanding",
                "-fno-builtin",
                "-fno-stack-protector",
                "-fno-unwind-tables",
                "-fno-asynchronous-unwind-tables",
                "-fno-common",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-DUACPI_BAREBONES_MODE",
                "-DUACPI_USE_BUILTIN_STRING",
                "-Ivendor/uacpi/include",
                "-c",
                source,
                "-o",
            ])
            .arg(&object);
        if target == "x86_64-unknown-none" {
            cmd.args([
                "-mno-red-zone",
                "-mgeneral-regs-only",
                "-mcmodel=kernel",
                "-fno-pic",
            ]);
        } else if target == "aarch64-unknown-none" {
            cmd.arg("-mgeneral-regs-only");
        }
        run(&mut cmd);
        objects.push(object);
    }
    let archive = out.join("libaluminos_uacpi.a");
    run(Command::new(archiver)
        .arg("crs")
        .arg(&archive)
        .args(objects));
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=aluminos_uacpi");
}
