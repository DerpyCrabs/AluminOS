"""Execute the actual handoff function with explicit scheduler/host receipts."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class PrimaryIdleHandoff(unittest.TestCase):
    def test_production_deadline_and_activity_paths(self):
        rustc = os.environ.get('RUSTC') or shutil.which('rustc')
        self.assertIsNotNone(rustc, 'existing pinned Rust compiler required')
        output = ROOT/'target/primary-idle-handoff'
        output.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix='production-', dir=output))
        fixture = ROOT/'tests/desktop-media/fixtures/primary-idle-handoff.rs'
        source = work/'fixture.rs'
        source.write_text('#[path='+json.dumps(str(ROOT/'kernel/src/primary_idle.rs'))+']\nmod primary_idle;\n'+fixture.read_text())
        for activity in (False, True):
            binary = work/('activity' if activity else 'deadline')
            command = [rustc, '--edition=2024', '--test', '--cfg', 'feature="native-primary-idle"', str(source), '-o', str(binary)]
            if activity: command += ['--cfg', 'feature="native-primary-idle-activity"']
            (work/(binary.name+'-command.json')).write_text(json.dumps(command)+'\n')
            with (work/(binary.name+'-compile.log')).open('wb') as log:
                compiled = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT)
            self.assertEqual(compiled.returncode, 0, (work/(binary.name+'-compile.log')).read_text())
            with (work/(binary.name+'-test.log')).open('wb') as log:
                tested = subprocess.run([str(binary)], stdout=log, stderr=subprocess.STDOUT)
            self.assertEqual(tested.returncode, 0, (work/(binary.name+'-test.log')).read_text())


if __name__ == '__main__': unittest.main()
