"""Compile actual input log blocks and profile predicate with side-effect probes."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]


# Host implementation of the boot selection cell used by browser_diagnostics.
BOOT_CELL = """
extern crate self as spin;
pub struct Once<T>(std::sync::OnceLock<T>);
impl<T> Once<T> {
    pub const fn new() -> Self { Self(std::sync::OnceLock::new()) }
    pub fn call_once(&self, init: impl FnOnce() -> T) -> &T { self.0.get_or_init(init) }
    pub fn get(&self) -> Option<&T> { self.0.get() }
}
"""


def guarded_block(source, masked, marker, guard):
    position = source.index(marker)
    start = masked.rfind(guard, 0, position)
    if start < 0:
        raise AssertionError("missing production guard for " + marker)
    brace = masked.index("{", start)
    depth, end = 1, brace + 1
    while depth:
        depth += (masked[end] == "{") - (masked[end] == "}")
        end += 1
    if position >= end:
        raise AssertionError("log escaped its production guard: " + marker)
    return source[start:end]


class Diagnostics(unittest.TestCase):
    def test_response_chunks_do_not_acquire_console_in_ordinary_local_profile(self):
        spec = importlib.util.spec_from_file_location("response_policy", ROOT / "scripts/arch-check.py")
        policy = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(policy)
        source = (ROOT / "kernel/src/browser_guest.rs").read_text()
        masked = policy.code_only(source)
        start = source.index("pub(crate) fn native_response_diagnostic(")
        brace = masked.index("{", start)
        depth, end = 1, brace + 1
        while depth:
            depth += (masked[end] == "{") - (masked[end] == "}")
            end += 1
        output = ROOT / "target" / "desktop-click-fix" / "response-diagnostics"
        output.mkdir(parents=True, exist_ok=True)
        archive = Path(tempfile.mkdtemp(prefix="run-", dir=output))
        harness = archive / "response.rs"
        harness.write_text(BOOT_CELL + '''
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize,AtomicBool,Ordering};
static RESPONSE_CONSOLE_HELD:AtomicBool=AtomicBool::new(false);
static RESPONSE_CONSOLE_ACTIVE:AtomicBool=AtomicBool::new(false);
static RESPONSE_CONSOLE_CONTENDED:AtomicBool=AtomicBool::new(false);
static RESPONSE_CONSOLE_RELEASED:AtomicBool=AtomicBool::new(false);
fn response_console_wait(_: &AtomicBool)->bool {panic!("unexpected contention probe")}
fn smp_log(_: std::fmt::Arguments<'_>) {panic!("unexpected probe log")}
static CONSOLE:AtomicUsize=AtomicUsize::new(0);
#[path="''' + str(ROOT / "kernel/src/memory_probe.rs") + '''"]
mod memory_probe;
#[path="''' + str(ROOT / "kernel/src/browser_diagnostics.rs") + '''"]
mod browser_diagnostics;
mod aluminos_http { pub mod worker {
    pub struct DestinationAnswer { pub addresses: Vec<[u8; 4]> }
    pub enum Data { Headers{status:u16,fields:Vec<()>}, Destination(DestinationAnswer), Body(Vec<u8>) }
    #[derive(Debug)] pub enum Terminal {Http(u32)}
    pub enum Output {Data(Data),Terminal(Terminal)}
}}
mod browser_http {
    pub fn terminal_error(t:&super::aluminos_http::worker::Terminal)->u32 {
        match t {super::aluminos_http::worker::Terminal::Http(code)=>*code}
    }
}
fn fatal()->!{panic!("console write failed")}
static RECORDS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
fn foreground_console(f:impl FnOnce(&mut String)) {
    CONSOLE.fetch_add(1,Ordering::Relaxed); f(&mut RECORDS.lock().unwrap());
}
''' + source[start:end] + '''
fn main() {
    use aluminos_http::worker::{Output,Data,Terminal};
    let profile=std::env::args().nth(1).unwrap();
    let module=format!("{profile}\n");
    browser_diagnostics::Diagnostic::parse((profile!="normal").then_some(module.as_bytes())).unwrap().activate_browser_profile();
    let body=Output::Data(Data::Body(vec![0;1378]));
    for chunk in 1..=588 {native_response_diagnostic(7,chunk * 1378,&body);}
    assert_eq!(CONSOLE.load(Ordering::Relaxed), 0);
    native_response_diagnostic(7,0,&Output::Data(Data::Headers{status:200,fields:vec![()]}));
    native_response_diagnostic(7,588*1378,&Output::Terminal(Terminal::Http(9)));
    native_response_diagnostic(8,0,&Output::Data(Data::Destination(aluminos_http::worker::DestinationAnswer{addresses:vec![[127,0,0,1]]})));
    assert_eq!(CONSOLE.load(Ordering::Relaxed), 3);
    let records = RECORDS.lock().unwrap();
    assert!(records.contains(&format!("id=7 bytes={}", 588 * 1378)));
    assert!(records.contains("id=7 finish=9"));
    assert!(records.contains("id=8 destination-addresses=1"));
}
''')
        binary = archive / "response"
        command = ["rustup", "run", "nightly-2026-10-26", "rustc", "--edition=2024",
                   str(harness), "-o", str(binary)]
        subprocess.run(command, check=True, capture_output=True, text=True)
        for profile in ["local-desktop", "page-load", "normal"]:
            subprocess.run([str(binary), profile], check=True, timeout=10)

    def test_actual_logs_skip_formatting_and_uart_in_ordinary_local_profile(self):
        spec = importlib.util.spec_from_file_location("arch_policy", ROOT / "scripts/arch-check.py")
        policy = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(policy)
        source = (ROOT / "kernel/src/browser_owner.rs").read_text()
        masked = policy.code_only(source)
        guard = "if crate::browser_diagnostics::verbose_diagnostics()"
        blocks = [guarded_block(source, masked, marker, guard) for marker in
                  ['"physical-input ns=', '"input-dispatch command=',
                   '"output-suspended-drain reports=', '"service-poll count=']]
        rejection = guarded_block(source, masked, '"input rejected status=',
                                  "if let crate::browser_input::Dispatch::Rejected(status)=result")
        root = ROOT / "target/desktop-click-fix/browser-diagnostics"
        root.mkdir(parents=True, exist_ok=True)
        archive = Path(tempfile.mkdtemp(prefix="run-", dir=root))
        harness = archive / "diagnostics.rs"
        harness.write_text(BOOT_CELL + r'''
use std::sync::atomic::{AtomicUsize,Ordering};
static LOGS:AtomicUsize=AtomicUsize::new(0);
static FORMATS:AtomicUsize=AtomicUsize::new(0);
static CLOCKS:AtomicUsize=AtomicUsize::new(0);
static LATENCY:AtomicUsize=AtomicUsize::new(0);
#[path="''' + str(ROOT / "kernel/src/memory_probe.rs") + r'''"]
mod memory_probe;
#[path="''' + str(ROOT / "kernel/src/browser_diagnostics.rs") + r'''"]
mod browser_diagnostics;
mod browser_guest {
    pub fn native_failure(args:std::fmt::Arguments<'_>) {
        let _=format!("{args}");super::LOGS.fetch_add(1,super::Ordering::Relaxed);
    }
    pub fn latency_record(args:std::fmt::Arguments<'_>) {
        super::LATENCY.fetch_add(1,super::Ordering::Relaxed);native_failure(args);
    }
}
mod application_runtime {pub use crate::browser_guest::native_failure as record;}
mod browser_input {#[derive(Debug)] pub enum Dispatch {Ready,Busy,Rejected(u32)}}
struct Probe;
impl std::fmt::Debug for Probe {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        FORMATS.fetch_add(1,Ordering::Relaxed);f.write_str("input")
    }
}
struct Host;
impl Host {fn now_ns(&self)->u64 {CLOCKS.fetch_add(1,Ordering::Relaxed);1}}
struct Owner {host:Host}
struct Batches(Vec<Vec<Probe>>);
impl Owner {
    fn run(&self,busy:bool) {
        let batches=Batches(vec![vec![Probe]]);
        let command=Probe;
        let result:Result<_,u32>=Ok(if busy {browser_input::Dispatch::Busy} else {browser_input::Dispatch::Ready});
        let count=4096u64;let network=7u64;let input=8u64;
''' + "\n".join(blocks) + r'''
    }
}
fn error_path() {
    let result=browser_input::Dispatch::Rejected(17);
''' + rejection + r'''
}
fn main() {
    let profile=std::env::args().nth(1).unwrap();
    let module=format!("{profile}\n");
    let selection=if profile=="normal"{None}else{Some(module.as_bytes())};
    browser_diagnostics::Diagnostic::parse(selection).unwrap().activate_browser_profile();
    let expected=profile!="local-desktop";
    assert_eq!(browser_diagnostics::verbose_diagnostics(),expected);
    let owner=Owner{host:Host};owner.run(false);
    assert_eq!(LOGS.load(Ordering::Relaxed),if expected {4} else {0});
    assert_eq!(FORMATS.load(Ordering::Relaxed),if expected {2} else {0});
    assert_eq!(CLOCKS.load(Ordering::Relaxed),usize::from(expected));
    owner.run(true); // Busy commands keep the existing no-log behavior.
    assert_eq!(LOGS.load(Ordering::Relaxed),if expected {7} else {0});
    assert_eq!(FORMATS.load(Ordering::Relaxed),if expected {3} else {0});
    assert_eq!(LATENCY.load(Ordering::Relaxed),if profile=="input-latency" {2} else {0});
    error_path(); // Genuine rejection remains observable in every profile.
    assert_eq!(LOGS.load(Ordering::Relaxed),if expected {8} else {1});
    println!("PASS actual production profile/log blocks: verbose={expected}");
}
''')
        binary = archive / "diagnostics"
        command = ["rustup", "run", "nightly-2026-10-26", "rustc", "--edition=2024",
                   "-A", "dead_code", "-O", str(harness), "-o", str(binary)]
        with (archive / "build.log").open("w") as log:
            subprocess.run(command, check=True, stdout=log, stderr=subprocess.STDOUT)
        for profile in ["normal", "local-desktop", "shell-input", "input-latency", "page-load"]:
            with (archive / (profile + "-run.log")).open("w") as log:
                subprocess.run([str(binary), profile], check=True, stdout=log, stderr=subprocess.STDOUT, timeout=10)
        (archive / "commands.json").write_text(json.dumps(command, indent=2) + "\n")


if __name__ == "__main__":
    unittest.main()
