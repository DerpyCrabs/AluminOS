use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let layout = match arch.as_str() {
        "x86_64" => root.join("../../../arch/x86_64/libc_stat.rs"),
        "aarch64" => root.join("../../../arch/aarch64/libc_stat.rs"),
        _ => panic!("unsupported libc ABI architecture: {arch}"),
    };
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("stat.rs"),
        format!("#[path = {layout:?}] pub mod stat;\n"),
    ).unwrap();
    println!("cargo:rerun-if-changed={}", layout.display());
    println!("cargo:rerun-if-changed=build.rs");
}
