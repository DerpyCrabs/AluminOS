use std::{env, fs, path::PathBuf};
fn main() {
    let cases = [
        ("CAPACITY", "Capacity"),
        ("MALFORMED_TABLE", "MalformedTable"),
        ("WRITE_TEXT", "WriteText"),
        ("WRITE_RODATA", "WriteRodata"),
        ("EXECUTE_DATA", "ExecuteData"),
        ("RETIRED_ALIAS", "RetiredAlias"),
    ];
    let selected: Vec<_> = cases
        .iter()
        .filter(|(feature, _)| {
            env::var_os(format!("CARGO_FEATURE_TEST_MEMORY_{feature}")).is_some()
        })
        .collect();
    let component_fatal = env::var_os("CARGO_FEATURE_TEST_COMPONENT_FATAL").is_some();
    let display = env::var_os("CARGO_FEATURE_TEST_DISPLAY").is_some();
    let probe_enabled = env::var_os("CARGO_FEATURE_TEST_MEMORY").is_some();
    let deliberate_failure = env::var_os("CARGO_FEATURE_TEST_FAIL").is_some();
    assert!(
        (selected.is_empty() && !probe_enabled)
            || (selected.len() == 1 && probe_enabled && !deliberate_failure),
        "memory test images require exactly one case, test-memory, and no test-fail"
    );
    assert!(
        !component_fatal || (!probe_enabled && !deliberate_failure),
        "component fatal image excludes memory and test-fail images"
    );
    assert!(
        !display || (!probe_enabled && !deliberate_failure && !component_fatal),
        "display image excludes all failure and memory probe images"
    );
    let selection = selected.first().map_or_else(String::new, |(_, variant)| {
        format!("const SELECTED_MEMORY_CASE: memory_probe::Case = memory_probe::Case::{variant};\n")
    });
    let target = env::var("TARGET").unwrap();
    let (arch, board) = match target.as_str() {
        "aarch64-unknown-none" => ("aarch64", "qemu-virt"),
        "x86_64-unknown-none" => ("x86_64", "qemu-q35"),
        _ => panic!("kernel requires a supported freestanding target"),
    };
    let unwind_init = if arch == "x86_64" {
        "arch::unwind::init"
    } else {
        "|| {}"
    };
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .unwrap()
        .to_owned();
    let arch_file = root.join(format!("arch/{arch}/mod.rs"));
    let board_file = root.join(format!("board/{board}/mod.rs"));
    let name = if probe_enabled {
        format!("const BOOT_ARCH_NAME: &str = {arch:?};\n")
    } else {
        String::new()
    };
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("platform.rs"), format!(
        "#[path = {arch_file:?}] mod arch;\n#[path = {board_file:?}] mod board;\nconst DELIBERATE_FAILURE: bool = {deliberate_failure};\nconst COMPONENT_FATAL: bool = {component_fatal};\nconst DISPLAY_CASE: bool = {display};\nconst PREPARE_COMPONENT_UNWIND: unsafe fn() = {unwind_init};\n{selection}{name}"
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
