use std::{env, path::PathBuf, process::Command};

fn run(command: &mut Command) {
    let status = command.status().expect("could not launch C toolchain");
    assert!(status.success(), "C toolchain failed: {command:?}");
}
fn main() {
    println!("cargo:rerun-if-changed=vendor/uacpi");
    println!("cargo:rerun-if-changed=bridge.c");
    println!("cargo:rerun-if-changed=runtime.c");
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
    // Full pinned interpreter, including events and resource conversion.
    let mut sources = vec![
        "bridge.c",
        "runtime.c",
        "vendor/uacpi/source/tables.c",
        "vendor/uacpi/source/types.c",
        "vendor/uacpi/source/uacpi.c",
        "vendor/uacpi/source/utilities.c",
        "vendor/uacpi/source/interpreter.c",
        "vendor/uacpi/source/opcodes.c",
        "vendor/uacpi/source/namespace.c",
        "vendor/uacpi/source/stdlib.c",
        "vendor/uacpi/source/opregion.c",
        "vendor/uacpi/source/default_handlers.c",
        "vendor/uacpi/source/io.c",
        "vendor/uacpi/source/notify.c",
        "vendor/uacpi/source/sleep.c",
        "vendor/uacpi/source/registers.c",
        "vendor/uacpi/source/resources.c",
        "vendor/uacpi/source/event.c",
        "vendor/uacpi/source/mutex.c",
        "vendor/uacpi/source/osi.c",
    ];
    if env::var_os("CARGO_FEATURE_HOST_FIXTURES").is_some() {
        sources.push("callback_fixture.c");
    }
    println!("cargo:rerun-if-changed=callback_fixture.c");
    for source in sources {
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
                "-DUACPI_SIZED_FREES",
                "-DALUMINOS_CHECKED_MMIO",
                "-DUACPI_USE_BUILTIN_STRING",
                "-Ivendor/uacpi/include",
                "-c",
                source,
                "-o",
            ])
            .arg(&object);
        if env::var_os("CARGO_FEATURE_HOST_FIXTURES").is_some() {
            cmd.arg("-DALUMINOS_HOST_FIXTURES");
        }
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
