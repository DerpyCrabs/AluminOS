"""Actual scheduler, handoff, and Host source; hardware register seam is explicit."""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def item(source, name):
    match = re.search(r'(?:(?:pub(?:\([^)]*\))?)\s+)?fn\s+'+re.escape(name)+r'\s*\(', source)
    if match is None:
        raise ValueError('missing source function '+name)
    opening = source.index('{', match.start())
    depth, end = 1, opening+1
    while depth:
        if source[end] == '{': depth += 1
        if source[end] == '}': depth -= 1
        end += 1
    return source[match.start():end]


class ComposedIdle(unittest.TestCase):
    def test_actual_scheduler_host_and_handoff_wake_contracts(self):
        if platform.machine() != 'aarch64':
            self.skipTest('actual scheduler composition executes on assigned ARM host')
        output = ROOT/'target/primary-idle-composed'
        output.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix='source-', dir=output))
        crate = work/'scheduler'
        shutil.copytree(ROOT/'kernel/scheduler', crate)
        with (crate/'Cargo.toml').open('a') as stream:
            stream.write('\n[features]\nnative-primary-idle=[]\nnative-primary-idle-activity=["native-primary-idle"]\n[workspace]\n')
        source = ROOT/'kernel/src/acpi_host.rs'
        host = source.read_text()
        imports = host[host.index('use aluminos_acpi::host'):].split('\n\n', 1)[0]
        pure = imports + '\n' + host[host.index('pub(crate) struct HostAdmission {'):host.index('/// First failed native allocation;')]
        native = host[host.index('impl BootstrapHost {'):]
        methods = '\n'.join(item(native, name) for name in (
            'foreground_available','dispatch','primary_idle_events','note_primary_idle_activity',
            'primary_idle_activity_admission','primary_idle_activity_unchanged','primary_idle_unchanged',
            'primary_idle_mask','arm_primary_idle','finish_primary_idle','drain_irq'))
        runtime = (ROOT/'arch/aarch64/runtime.rs').read_text()
        stamp = runtime[runtime.index('pub(crate) struct IdleArmStamp'):runtime.index('#[cfg(not(test))]')]
        fixture = ROOT/'tests/desktop-media/fixtures/primary-idle-host.rs'
        body = fixture.read_text().replace('// ACTUAL_HOST_PURE_SOURCE', pure).replace('// ACTUAL_HOST_METHODS', methods)
        body = body.replace('// ACTUAL_ARM_STAMP', stamp).replace('// ACTUAL_COMPARE_MATCHES', item(runtime,'idle_compare_matches'))
        body = body.replace('// ACTUAL_PRIMARY_IDLE_MODULE', '#[cfg(test)] #[path='+json.dumps(str(ROOT/'kernel/src/primary_idle.rs'))+'] mod primary_idle;')
        (work/'actual-host-methods.rs').write_text(methods)
        (work/'composed-root.rs').write_text(body)
        with (crate/'src/lib.rs').open('a') as stream: stream.write('\n'+body)
        tests = ROOT/'tests/desktop-media/fixtures/primary-idle-scheduler.rs'
        with (crate/'src/tests.rs').open('a') as stream: stream.write('\n'+tests.read_text())
        from test_legacy_idle import branch
        legacy = branch((ROOT/'kernel/src/browser_guest.rs').read_text())
        with (crate/'src/tests.rs').open('a') as stream:
            stream.write('''
fn production_legacy_poll(host:&BootstrapHost,scheduler:&Scheduler<'_,IdleClock>,_next_deadline:Option<u64>) {
    use crate::host::Host as _;
    fn require<T,E:core::fmt::Debug>(value:Result<T,E>)->T {value.unwrap()}
'''+legacy+'\n}\n')
        command = ['rustup','run','nightly-2026-10-26','cargo','test','--offline','--manifest-path',str(crate/'Cargo.toml'),
                   '--features','native-primary-idle-activity','--target','aarch64-unknown-linux-gnu',
                   '-j','2','composed_idle','--','--test-threads=1']
        (work/'command.json').write_text(json.dumps(command)+'\n')
        env = dict(os.environ, CARGO_TARGET_DIR=str(ROOT/'target/host-fixtures'))
        with (work/'run.log').open('wb') as log:
            actual = subprocess.run(command,cwd=work,env=env,stdout=log,stderr=subprocess.STDOUT,timeout=120)
        files = [source, ROOT/'kernel/src/primary_idle.rs', ROOT/'arch/aarch64/runtime.rs', fixture, tests]
        (work/'sources.json').write_text(json.dumps({str(path):hashlib.sha256(path.read_bytes()).hexdigest() for path in files},indent=2)+'\n')
        self.assertEqual(actual.returncode,0,(work/'run.log').read_text())
        self.assertIn('8 passed; 0 failed', (work/'run.log').read_text())


if __name__ == '__main__': unittest.main()
