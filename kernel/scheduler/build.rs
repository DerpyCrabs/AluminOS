use std::{env, fs, path::PathBuf};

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
}
