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
}
