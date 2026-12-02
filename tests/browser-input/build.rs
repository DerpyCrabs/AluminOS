//! Compile the exact State routing method with the real Desktop/Seat and small
//! display/chrome ports. No copied routing predicate can drift from production.
use std::{env,fs,path::PathBuf};
fn main() {
    let path=PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../kernel/src/browser_services.rs");
    println!("cargo:rerun-if-changed={}",path.display());
    let source=fs::read_to_string(path).unwrap();
    let configure = source.lines().find(|line| line.starts_with("struct Configure ")).unwrap();
    let applied = source.lines().find(|line| line.trim_start().starts_with("pub fn applied_configure(")).unwrap();
    let start=source.find("    pub fn route_input(").unwrap();
    let end=start+source[start..].find("    pub fn clear_preedit(").unwrap();
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("route_input.rs"),format!("{configure}\nimpl State {{\n{applied}\n{}\n}}",&source[start..end])).unwrap();
    let start=source.find("    fn refresh_preedit_scene(").unwrap();
    let end=start+source[start..].find("    pub fn render(").unwrap();
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("preedit_scene.rs"),format!("impl State {{\n{}\n}}",&source[start..end])).unwrap();
}
