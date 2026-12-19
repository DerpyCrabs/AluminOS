use std::{
    env, fs,
    path::PathBuf,
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    if target != host {
        return;
    }

    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../..");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let source = manifest.join("derpl/boot_tables");
    let bridge = root.join("kernel/src/derpl_bridge.rs");
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });

    for path in [&compiler, &source, &bridge] {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    for (args, file) in [
        (&["build", ".", "--lib", "--release"][..], "libboot_tables.a"),
        (
            &["emit-rust-ffi", ".", "--module", "--freestanding", "--no-alloc"][..],
            "boot_tables_ffi.rs",
        ),
    ] {
        let status = Command::new(&compiler)
            .current_dir(&source)
            .args(args)
            .arg("--target-dir")
            .arg(out.join("derpl-boot_tables"))
            .arg("-o")
            .arg(out.join(file))
            .status()
            .unwrap_or_else(|e| panic!("run DerpL for boot_tables: {e}"));
        assert!(status.success(), "failed to build {file}");
    }

    let ffi_path = out.join("boot_tables_ffi.rs");
    let ffi_text = fs::read_to_string(&ffi_path).unwrap().replace(
        "unsafe extern \"C\" {",
        "#[link(name = \"boot_tables\", kind = \"static\")]\nunsafe extern \"C\" {",
    );
    fs::write(&ffi_path, ffi_text).unwrap();
    println!("cargo:rustc-link-search=native={}", out.display());

    let text = fs::read_to_string(&bridge).unwrap();
    let (_, rest) = text.split_once("pub(crate) mod boot_tables {").unwrap();
    let (body, _) = rest.split_once("\n}").unwrap();
    let body = body.split("\n    #[test]\n").next().unwrap();
    let exported = format!("#[allow(dead_code)]\npub(crate) mod boot_tables {{{body}\n}}\n");
    fs::write(out.join("boot_tables_bridge.rs"), exported).unwrap();
}
