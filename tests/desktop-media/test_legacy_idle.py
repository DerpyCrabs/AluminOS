"""Execute the exact legacy branch with real scheduler run/wake/deadline state."""
import hashlib
import json
import os
import platform
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def branch(source):
    anchor = '#[cfg(not(feature="native-primary-idle"))]'
    start = source.index(anchor, source.index('if let RunResult::Idle'))
    opening = source.index('{', start)
    depth = 1
    index = opening+1
    while depth:
        if source[index] == '{': depth += 1
        if source[index] == '}': depth -= 1
        index += 1
    return source[opening+1:index-1]


class LegacyIdle(unittest.TestCase):
    def test_actual_legacy_branch_with_actual_scheduler(self):
        if platform.machine() != 'aarch64':
            self.skipTest('actual scheduler fixture executes on the assigned ARM host')
        output = ROOT/'target/legacy-idle-regression'
        output.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix='source-', dir=output))
        crate = work/'scheduler'
        shutil.copytree(ROOT/'kernel/scheduler', crate)
        # Isolate this real crate without changing its source or dependencies.
        with (crate/'Cargo.toml').open('a') as stream:
            stream.write('\n[features]\ntest-browser-idle-counters=[]\n[workspace]\n')
        with (crate/'src/lib.rs').open('a') as stream:
            stream.write('''
#[cfg(test)] mod browser_idle_counters {pub enum Counter {LegacyStallCalls,LegacyStallNs}}
#[cfg(test)] mod browser_idle {
    use core::sync::atomic::{AtomicU64,Ordering};
    pub static CALLS:AtomicU64=AtomicU64::new(0);
    pub static NS:AtomicU64=AtomicU64::new(0);
    pub struct Counters;
    pub static COUNTERS:Counters=Counters;
    impl Counters {pub fn add(&self,c:crate::browser_idle_counters::Counter,n:u64) {
        match c {crate::browser_idle_counters::Counter::LegacyStallCalls=>CALLS.fetch_add(n,Ordering::Relaxed),
                 crate::browser_idle_counters::Counter::LegacyStallNs=>NS.fetch_add(n,Ordering::Relaxed)};
    }}
}
''')
        source = ROOT/'kernel/src/browser_guest.rs'
        body = branch(source.read_text())
        fixture = ROOT/'tests/desktop-media/fixtures/legacy-idle-poll.rs'
        appended = '\n'+fixture.read_text()+'''
fn production_legacy_poll(host:&LegacyPollHost,scheduler:&Scheduler<'_,TestHost>,next_deadline:Option<u64>) {
    fn require<T,E:core::fmt::Debug>(result:Result<T,E>)->T {result.unwrap()}
    let before=crate::browser_idle::CALLS.load(core::sync::atomic::Ordering::Relaxed);
    let before_ns=crate::browser_idle::NS.load(core::sync::atomic::Ordering::Relaxed);
    let stalls=host.stalls.get();
'''+body+'''
    let actual_stalls=host.stalls.get()-stalls;
    assert_eq!(crate::browser_idle::CALLS.load(core::sync::atomic::Ordering::Relaxed)-before,actual_stalls);
    assert_eq!(crate::browser_idle::NS.load(core::sync::atomic::Ordering::Relaxed)-before_ns,actual_stalls*50_000);
}
'''
        with (crate/'src/tests.rs').open('a') as stream: stream.write(appended)
        (work/'production-branch.rs').write_text(body)
        cargo = os.environ.get('CARGO') or shutil.which('cargo') or str(Path.home()/'.cargo/bin/cargo')
        command = [cargo,'+nightly-2026-10-26','test','--offline','--manifest-path',str(crate/'Cargo.toml'),
                   '--target','aarch64-unknown-linux-gnu','--features','test-browser-idle-counters',
                   '-j','2','legacy_poll','--','--test-threads=1']
        (work/'command.json').write_text(json.dumps(command)+'\n')
        env = dict(os.environ, CARGO_TARGET_DIR=str(work/'target'))
        with (work/'run.log').open('wb') as log:
            completed = subprocess.run(command,cwd=work,env=env,stdout=log,stderr=subprocess.STDOUT,timeout=120)
        (work/'source.json').write_text(json.dumps(dict(browser_guest_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),
            fixture_sha256=hashlib.sha256(fixture.read_bytes()).hexdigest(),exit=completed.returncode),indent=2)+'\n')
        self.assertEqual(completed.returncode,0,(work/'run.log').read_text())


if __name__ == '__main__': unittest.main()
