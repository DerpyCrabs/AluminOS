use std::{env, fs, path::PathBuf};
fn main() {
    let target = env::var("TARGET").unwrap();
    let (arch, board) = match target.as_str() {
        "aarch64-unknown-none" => ("aarch64", "qemu-virt"),
        "x86_64-unknown-none" => ("x86_64", "qemu-q35"),
        _ => panic!("kernel requires a supported freestanding target"),
    };
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .to_owned();
    let arch_file = root.join(format!("arch/{arch}/mod.rs"));
    let board_file = root.join(format!("board/{board}/mod.rs"));
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("platform.rs"), format!(
        "#[path = {arch_file:?}] mod arch;\n#[path = {board_file:?}] mod board;\nconst DELIBERATE_FAILURE: bool = {};\n", env::var_os("CARGO_FEATURE_TEST_FAIL").is_some()
    )).unwrap();
    println!(
        "cargo:rustc-link-arg=-T{}",
        root.join(format!("arch/{arch}/linker.ld")).display()
    );
    println!("cargo:rustc-link-arg=-zmax-page-size=4096");
    for dir in ["arch", "board"] {
        println!("cargo:rerun-if-changed={}", root.join(dir).display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}
