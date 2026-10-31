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
        harness.write_text(r'''
use std::sync::atomic::{AtomicUsize,Ordering};
static LOGS:AtomicUsize=AtomicUsize::new(0);
static FORMATS:AtomicUsize=AtomicUsize::new(0);
static CLOCKS:AtomicUsize=AtomicUsize::new(0);
static LATENCY:AtomicUsize=AtomicUsize::new(0);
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
    let expected=std::env::args().nth(1).unwrap()=="verbose";
    assert_eq!(browser_diagnostics::verbose_diagnostics(),expected);
    let owner=Owner{host:Host};owner.run(false);
    assert_eq!(LOGS.load(Ordering::Relaxed),if expected {4} else {0});
    assert_eq!(FORMATS.load(Ordering::Relaxed),if expected {2} else {0});
    assert_eq!(CLOCKS.load(Ordering::Relaxed),usize::from(expected));
    owner.run(true); // Busy commands keep the existing no-log behavior.
    assert_eq!(LOGS.load(Ordering::Relaxed),if expected {7} else {0});
    assert_eq!(FORMATS.load(Ordering::Relaxed),if expected {3} else {0});
    assert_eq!(LATENCY.load(Ordering::Relaxed),if cfg!(feature="test-input-latency") {2} else {0});
    error_path(); // Genuine rejection remains observable in every profile.
    assert_eq!(LOGS.load(Ordering::Relaxed),if expected {8} else {1});
    println!("PASS actual production profile/log blocks: verbose={expected}");
}
''')
        named = ["test-browser-shell-input", "test-input-latency", "test-page-load",
                 "test-browser-speedometer", "test-mapping-benchmark", "test-memory-compare",
                 "test-owner-ledger", "test-browser-idle-counters"]
        profiles = [("nonlocal", [], True), ("local", ["test-browser-local-desktop"], False)]
        profiles += [(name, ["test-browser-local-desktop", name], True) for name in named]
        commands = []
        for label, features, verbose in profiles:
            binary = archive / label
            command = ["rustup", "run", "nightly-2026-10-26", "rustc", "--edition=2024",
                       "-A", "dead_code", "-O", str(harness), "-o", str(binary)]
            for feature in features:
                command += ["--cfg", f'feature="{feature}"']
            commands.append(command)
            with (archive / (label + "-build.log")).open("w") as log:
                subprocess.run(command, check=True, stdout=log, stderr=subprocess.STDOUT)
            with (archive / (label + "-run.log")).open("w") as log:
                subprocess.run([str(binary), "verbose" if verbose else "quiet"], check=True,
                               stdout=log, stderr=subprocess.STDOUT, timeout=10)
        (archive / "commands.json").write_text(json.dumps(commands, indent=2) + "\n")
        self.assertEqual(len(profiles), 10)


if __name__ == "__main__":
    unittest.main()
