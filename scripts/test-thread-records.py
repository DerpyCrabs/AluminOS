#!/usr/bin/env python3
"""Run production record ownership tests with a host mutex adapter."""
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
out = root/'target/thread-record-tests'
out.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(dir=out) as work:
    work = Path(work)
    source = '''extern crate alloc;
extern crate self as spin;
pub struct Mutex<T>(std::sync::Mutex<T>);
impl<T> Mutex<T> {
 pub const fn new(value:T)->Self{Self(std::sync::Mutex::new(value))}
 pub fn lock(&self)->std::sync::MutexGuard<'_,T>{self.0.lock().unwrap()}
}
'''
    source += '#[path="'+str(root/'kernel/src/thread_records.rs')+'"] mod records;\n'
    (work/'test.rs').write_text(source)
    subprocess.run(['rustc', '--edition=2024', '--test', str(work/'test.rs'), '-o', str(work/'test')], check=True)
    subprocess.run([str(work/'test')], check=True, timeout=10)
