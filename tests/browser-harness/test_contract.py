"""Focused harness contract checks; run on Mind."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

class Contract(unittest.TestCase):
    def test_dependency_builder_cannot_build_retired_engine(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)/'must-not-be-created'
            env = dict(os.environ, CXX_WORK=str(work))
            for stage in ('js', 'gfx', 'media', 'native-browser', 'web-prerequisites', 'web-syntax', 'web-full-probe', 'host-tools'):
                result = subprocess.run(['bash', str(ROOT/'toolchains/cxx/dependencies.sh'), stage, 'x86_64'],
                                        env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn('Unknown dependency stage', result.stderr)
                self.assertFalse(work.exists())


    def test_bootstrap_records_use_explicit_browser_boundary(self):
        valid = ("AluminOS: BOOT-STATE v1 arch=x86_64 phase=before-console\n"
                 "sp-sample=0x1000 extent=unknown CR0=0x1 CR3=0x2 CR4=0x3 EFER=0x4 PAT=0x5\n"
                 "CPUID pa-bits=40 nx=true pat=true MTRR present\n"
                 "AluminOS: BOOT-STATE end support=unvalidated\n"
                 "image-physical=0x1000 hhdm=0xffff800000000000\n"
                 "AluminOS: OWNED-MEMORY roots=1 tables=2 leaves=1 page-size=4096\n"
                 "AluminOS: ACPI reread checksum=ok\n"
                 "AluminOS: BROWSER entry-result=0 startup=ready\n")
        marker = 'AluminOS: BROWSER entry-result=0 startup=ready\n'
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'serial'
            for script in ('test-boot-state.py', 'test-memory-takeover.py'):
                def run(text, browser=True):
                    path.write_text(text)
                    return subprocess.run(['python3', str(ROOT/'scripts'/script)] +
                        (['--browser'] if browser else []) + ['x86_64', str(path)], capture_output=True).returncode
                self.assertEqual(run(valid), 0)
                for bad in (valid.replace(marker, ''), valid+marker,
                            valid.replace('entry-result=0', 'entry-result=1'),
                            marker+valid.replace(marker, ''), valid+'AluminOS: TEST FAIL\n'):
                    self.assertNotEqual(run(bad), 0)
                self.assertNotEqual(run(valid, False), 0)
                self.assertEqual(run(valid+'AluminOS: TEST PASS\n', False), 0)

    def test_invalid_target_is_rejected_before_remote_access(self):
        env = {key:value for key,value in os.environ.items() if not key.startswith('ALUMINOS_')}
        for args, error in ((['build','--target','invalid'], 'Invalid target'),
                            (['run','--target','all','--case','pass'], 'run requires one explicit')):
            result = subprocess.run(['bash', str(ROOT/'scripts/remote.sh'), *args], env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn(error, result.stderr)

if __name__ == '__main__':
    unittest.main()
