"""Exercise remote.sh with real rsync and a local stand-in for SSH."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class RemoteTests(unittest.TestCase):
    def test_browser_selection_rejects_old_engine_before_contacting_runner(self):
        with tempfile.TemporaryDirectory() as directory:
            base=Path(directory);binary=base/'bin';binary.mkdir()
            marker=base/'contacted'
            ssh=binary/'ssh'
            ssh.write_text('#!/bin/sh\ntouch "$TEST_CONTACT"\nexit 99\n');ssh.chmod(0o755)
            clean={k:v for k,v in os.environ.items() if not k.startswith('ALUMINOS_')}
            clean.update(PATH=str(binary)+':'+clean['PATH'],TEST_CONTACT=str(marker))
            def run(case,extra):
                marker.unlink(missing_ok=True)
                result=subprocess.run(['bash',str(ROOT/'scripts/remote.sh'),'build','--target','x86_64','--case',case],
                                      env=dict(clean,**extra),capture_output=True,text=True)
                return result,marker.exists()
            result,contacted=run('browser',{})
            self.assertEqual(result.returncode,2);self.assertFalse(contacted)
            self.assertIn('ALUMINOS_CURRENT_ENGINE',result.stderr)
            current={'ALUMINOS_CURRENT_ENGINE':'/absolute/manifest.json@'+'a'*64}
            for key in ('ALUMINOS_ARM_BROWSER_CANDIDATE','ALUMINOS_X86_BROWSER_CANDIDATE','ALUMINOS_X86_CXX_ENTRY_ROOT'):
                result,contacted=run('browser',dict(current,**{key:'retired'}))
                self.assertEqual(result.returncode,2);self.assertFalse(contacted)
                self.assertIn('Retired browser',result.stderr)
            result,contacted=run('browser',current)
            self.assertTrue(contacted,result.stdout+result.stderr)
            self.assertNotEqual(result.returncode,0)

    def test_incremental_sync_deletions_cache_and_current_results(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            project, remote, binary = (base/name for name in ('project', 'remote', 'bin'))
            for path in (project/'scripts', project/'xtask', remote, binary): path.mkdir(parents=True)
            shutil.copyfile(ROOT/'scripts/remote.sh', project/'scripts/remote.sh')
            shutil.copyfile(ROOT/'xtask/report.py', project/'xtask/report.py')
            (project/'keep').write_text('same bytes')
            (project/'remove').write_text('obsolete source')
            (remote/'target').mkdir()
            (remote/'target/cargo-cache').write_text('compiled dependency')
            logs = remote/'target/xtask/logs'
            for run in ('run-1-1', 'run-2-2'):
                (logs/run).mkdir(parents=True)
                (logs/run/'result.txt').write_text(run)
                (logs/run/'source').symlink_to('/runner-only/checkout')
                (logs/run/'qemu-system-aarch64').write_text('large reusable input')
            (binary/'ssh').write_text('''#!/usr/bin/env python3
import sys
if 'realpath' in sys.argv[-1]: print('/home/crab/Projects/AluminOS-build')
else:
 sys.stdin.read()
 print('Invocation: /home/crab/Projects/AluminOS-build/target/xtask/logs/run-2-2')
''')
            (binary/'rsync').write_text('''#!/usr/bin/env python3
import os, subprocess, sys
args = [arg.replace('spark-3:/home/crab/Projects/AluminOS-build', os.environ['TEST_REMOTE']) for arg in sys.argv[1:]]
sys.exit(subprocess.run([os.environ['REAL_RSYNC'], *args]).returncode)
''')
            for path in binary.iterdir(): path.chmod(0o755)
            env = {k:v for k,v in os.environ.items() if not k.startswith('ALUMINOS_')}
            env.update(PATH=str(binary)+':'+env['PATH'], TEST_REMOTE=str(remote), REAL_RSYNC=shutil.which('rsync'))
            def run():
                result = subprocess.run(['bash',str(project/'scripts/remote.sh'),'run','--target','aarch64','--case','pass'],env=env,capture_output=True,text=True)
                self.assertEqual(result.returncode,0,result.stdout+result.stderr)
            run()
            mtime = (remote/'keep').stat().st_mtime_ns
            (project/'remove').unlink()
            (project/'new').write_text('new source')
            run()
            self.assertFalse((remote/'remove').exists())
            self.assertEqual((remote/'new').read_text(),'new source')
            self.assertEqual((remote/'keep').stat().st_mtime_ns,mtime)
            self.assertEqual((remote/'target/cargo-cache').read_text(),'compiled dependency')
            evidence = list((project/'target/remote-evidence/spark-3').glob('run.*'))
            self.assertEqual(len(evidence),2)
            self.assertTrue((project/'target/remote-evidence/spark-3/latest.json').is_file())
            for output in evidence:
                self.assertTrue((output/'summary.json').is_file())
                self.assertEqual([p.name for p in (output/'logs').iterdir()],['run-2-2'])
                self.assertEqual((output/'logs/run-2-2/result.txt').read_text(),'run-2-2')
                self.assertFalse((output/'logs/run-2-2/qemu-system-aarch64').exists())
                self.assertFalse((output/'logs/run-2-2/source').is_symlink())


if __name__ == '__main__': unittest.main()
