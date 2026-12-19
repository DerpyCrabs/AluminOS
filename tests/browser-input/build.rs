use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn build_router(root: &Path, out: &Path) {
    let compiler = env::var_os("ALUMINOS_DERPL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join("Projects/DerpL/bin/derp")
        });
    let source = root.join("ui/desktop/derpl/input_router");
    let bridge = root.join("kernel/src/derpl_bridge.rs");
    println!("cargo:rerun-if-env-changed=ALUMINOS_DERPL_BIN");
    for path in [&compiler, &source, &bridge] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    for (args, file) in [
        (
            &["build", ".", "--lib", "--release"][..],
            "libinput_router.a",
        ),
        (
            &["emit-rust-ffi", ".", "--module"][..],
            "input_router_ffi.rs",
        ),
    ] {
        let status = Command::new(&compiler)
            .current_dir(&source)
            .args(args)
            .arg("--target-dir")
            .arg(out.join("derpl"))
            .arg("-o")
            .arg(out.join(file))
            .status()
            .expect("run DerpL");
        assert!(status.success(), "failed to build {file}");
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=input_router");

    // Use the kernel's bindings and aliases in every test binary.
    let source = fs::read_to_string(bridge).unwrap();
    let (_, body) = source.split_once("pub(crate) mod input_router {").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    let bindings = body.replace("pub(crate) use", "pub use");
    fs::write(
        out.join("router.rs"),
        format!("mod bindings {{ {bindings} }}\n{HOST}"),
    )
    .unwrap();
}

const HOST: &str = r#"
pub use bindings::*;
use std::sync::{Mutex, MutexGuard};

// A test thread owns the process-wide seat and delivery slot together.
fn enter() {
    static OWNER: Mutex<()> = Mutex::new(());
    thread_local! {
        static GUARD: MutexGuard<'static, ()> = OWNER.lock().unwrap_or_else(|e| e.into_inner());
    }
    GUARD.with(|_| {});
}

pub fn seat_new(out: &mut RouterCommandBatch) {
    enter();
    bindings::seat_new(out);
}

pub fn reserve(work: bool) -> u64 {
    enter();
    bindings::reserve(work)
}
"#;

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    build_router(&root, &out);
    let path = root.join("kernel/src/desktop_state.rs");
    println!("cargo:rerun-if-changed={}", path.display());
    let source = fs::read_to_string(path).unwrap();
    let configure = source
        .lines()
        .find(|line| line.starts_with("struct Configure "))
        .unwrap();
    let applied = source
        .lines()
        .find(|line| line.trim_start().starts_with("pub fn applied_configure("))
        .unwrap();
    let start = source.find("    pub fn route_input(").unwrap();
    let end = start + source[start..].find("    pub fn render(").unwrap();
    fs::write(
        out.join("route_input.rs"),
        format!(
            "#[allow(dead_code)]\n{configure}\nimpl State {{\n{applied}\n{}\n}}",
            &source[start..end]
        ),
    )
    .unwrap();
}
