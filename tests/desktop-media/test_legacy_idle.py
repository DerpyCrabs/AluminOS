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
    anchor = 'if legacy {'
    start = source.index(anchor)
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
            stream.write('\n[workspace]\n')
        source = ROOT/'kernel/src/primary_idle_probe.rs'
        body = branch(source.read_text())
        fixture = ROOT/'tests/desktop-media/fixtures/legacy-idle-poll.rs'
        appended = '\n'+fixture.read_text()+'''
fn production_legacy_poll(host:&LegacyPollHost,scheduler:&Scheduler<'_,TestHost>,next_deadline:Option<u64>) {
'''+body+'''
}
'''
        with (crate/'src/tests.rs').open('a') as stream: stream.write(appended)
        (work/'production-branch.rs').write_text(body)
        command = ['rustup','run','nightly-2026-10-26','cargo','test','--offline','--manifest-path',str(crate/'Cargo.toml'),
                   '--target','aarch64-unknown-linux-gnu',
                   '-j','2','legacy_poll','--','--test-threads=1']
        (work/'command.json').write_text(json.dumps(command)+'\n')
        env = dict(os.environ, CARGO_TARGET_DIR=str(ROOT/'target/host-fixtures'))
        with (work/'run.log').open('wb') as log:
            completed = subprocess.run(command,cwd=work,env=env,stdout=log,stderr=subprocess.STDOUT,timeout=120)
        (work/'source.json').write_text(json.dumps(dict(primary_idle_probe_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),
            fixture_sha256=hashlib.sha256(fixture.read_bytes()).hexdigest(),exit=completed.returncode),indent=2)+'\n')
        self.assertEqual(completed.returncode,0,(work/'run.log').read_text())


if __name__ == '__main__': unittest.main()
