"""Exercise remote.sh with real rsync and a local stand-in for SSH."""
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def isolated_project(base):
    project = base/'project'
    for folder, files in [('scripts', ('remote.sh', 'machine_config.py', 'machines.json', 'evidence.filter', 'runner-spans.py')),
                          ('xtask', ('report.py',))]:
        (project/folder).mkdir(parents=True)
        for name in files:
            shutil.copyfile(ROOT/folder/name, project/folder/name)
    return project


class RemoteTests(unittest.TestCase):
    def test_shared_machine_composition_and_runtime_selection(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            project = isolated_project(base)
            binary = base/'bin'
            binary.mkdir()
            marker = base/'contacted'
            ssh = binary/'ssh'
            ssh.write_text('#!/bin/sh\ntouch "$TEST_CONTACT"\nexit 99\n')
            ssh.chmod(0o755)
            env = {k:v for k,v in os.environ.items() if not k.startswith('ALUMINOS_')}
            env.update(PATH=str(binary)+':'+env['PATH'], TEST_CONTACT=str(marker))
            def run(arguments):
                marker.unlink(missing_ok=True)
                result = subprocess.run(['bash', str(project/'scripts/remote.sh'), *arguments],
                                        cwd=project, env=env, capture_output=True, text=True)
                return result, marker.exists()
            for arguments in (
                ['run', '--machine', 'spark-3', '--case', 'browser'],
                ['run', '--machine', 'mind', '--case', 'browser-nvidia'],
                ['build'],
                ['build', '--machine', 'mind', '--case', 'browser'],
                ['build', '--machine', 'mind', '--target', 'x86_64'],
                ['run', '--machine', 'mind', '--case', 'pass'],
                ['ext4-check', '--target', 'x86_64', '--runner', 'spark-2'],
            ):
                with self.subTest(arguments=arguments):
                    result, contacted = run(arguments)
                    self.assertEqual(result.returncode, 2, result.stdout+result.stderr)
                    if '--case' in arguments:
                        self.assertIn('Unknown argument: --case', result.stderr)
                    self.assertFalse(contacted)
            for arguments in (
                ['build', '--machine', 'mind'],
                ['build', '--machine', 'spark-1'],
                ['build', '--machine', 'spark-2'],
                ['build', '--machine', 'spark-3'],
                ['run', '--machine', 'spark-3'],
                ['run', '--machine', 'mind', '--timeout', '60'],
                ['run', '--machine', 'mind', '--gpu', 'nvidia'],
                ['run', '--machine', 'mind', '--gpu', 'virtio'],
                ['ext4-check', '--machine', 'mind'],
                ['ext4-check', '--machine', 'spark-2'],
            ):
                with self.subTest(arguments=arguments):
                    result, contacted = run(arguments)
                    self.assertTrue(contacted, result.stdout+result.stderr)
                    self.assertNotEqual(result.returncode, 0)

    def test_incremental_sync_deletions_cache_and_current_results(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            project = isolated_project(base)
            remote, binary = base/'remote', base/'bin'
            remote.mkdir()
            binary.mkdir()
            (project/'keep').write_text('same bytes')
            (project/'remove').write_text('obsolete source')
            (remote/'target').mkdir()
            (remote/'target/cargo-cache').write_text('compiled dependency')
            logs = remote/'target/xtask/logs'
            for run in ('run-1-1', 'run-2-2'):
                (logs/run).mkdir(parents=True)
                (logs/run/'result.txt').write_text(run)
                (logs/run/'source').symlink_to('/runner-only/checkout')
                (logs/run/'qemu-system-x86_64').write_text('large reusable input')
            cycle = logs/'run-2-2/cycle-1'
            cycle.mkdir()
            disks = ('system-root.raw', 'boot-disk.raw', 'runtime-root.raw',
                     'root-after.raw', 'block-test.raw', 'ext4-after-oracle.raw')
            for name in disks:
                (cycle/name).write_bytes(b'retained disk evidence')
            (logs/'run-2-2/system-root.raw').write_bytes(b'invocation disk evidence')
            retained = {'game.png': b'extracted screenshot',
                        'serial.log': b'AluminOS: TEST FAIL\n',
                        'outcome.json': b'{"success":false,"error":"retained failure"}',
                        'boot-disk.json': b'{"partitions":[]}',
                        'raw-measurements.json': b'{"samples":[]}' }
            for name, data in retained.items():
                (cycle/name).write_bytes(data)
            (binary/'ssh').write_text('''#!/usr/bin/env python3
import sys
if 'realpath' in sys.argv[-1]: print('/home/crab/Projects/AluminOS-build')
else:
 sys.stdin.read()
 print('Invocation: /home/crab/Projects/AluminOS-build/target/xtask/logs/run-2-2')
''')
            (binary/'rsync').write_text('''#!/usr/bin/env python3
import os, subprocess, sys
args = [arg.replace('mind:/home/crab/Projects/AluminOS-build', os.environ['TEST_REMOTE']) for arg in sys.argv[1:]]
sys.exit(subprocess.run([os.environ['REAL_RSYNC'], *args]).returncode)
''')
            for path in binary.iterdir(): path.chmod(0o755)
            env = {k:v for k,v in os.environ.items() if not k.startswith('ALUMINOS_')}
            env.update(PATH=str(binary)+':'+env['PATH'], TEST_REMOTE=str(remote), REAL_RSYNC=shutil.which('rsync'))
            def run():
                result = subprocess.run(['bash',str(project/'scripts/remote.sh'),'run','--machine','mind'],env=env,capture_output=True,text=True)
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
            evidence = list((project/'target/remote-evidence/mind').glob('run.*'))
            self.assertEqual(len(evidence),2)
            self.assertTrue((project/'target/remote-evidence/mind/latest.json').is_file())
            for output in evidence:
                self.assertTrue((output/'summary.json').is_file())
                self.assertEqual([p.name for p in (output/'logs').iterdir()],['run-2-2'])
                self.assertEqual((output/'logs/run-2-2/result.txt').read_text(),'run-2-2')
                self.assertFalse((output/'logs/run-2-2/qemu-system-x86_64').exists())
                self.assertFalse((output/'logs/run-2-2/source').is_symlink())
                collected = output/'logs/run-2-2'
                self.assertEqual(list(collected.rglob('*.raw')), [])
                for name, data in retained.items():
                    self.assertEqual((collected/'cycle-1'/name).read_bytes(), data)
                summary = json.loads((output/'summary.json').read_text())
                invocation = summary['invocations'][0]
                remote_invocation = '/home/crab/Projects/AluminOS-build/target/xtask/logs/run-2-2'
                self.assertEqual(invocation['remote_directory'], remote_invocation)
                guest = invocation['guests'][0]
                self.assertEqual(guest['remote_directory'], remote_invocation+'/cycle-1')
                self.assertFalse(guest['verification_complete'])
                self.assertEqual(guest['outcome']['error'], 'retained failure')
            for name in disks:
                self.assertEqual((cycle/name).read_bytes(), b'retained disk evidence')
            self.assertEqual((logs/'run-2-2/system-root.raw').read_bytes(), b'invocation disk evidence')

    def test_mind_unthrottled_jobs_and_desktop_local_check_nudge(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            project, remote, binary = (base/name for name in ('project', 'remote', 'bin'))
            for path in (project/'scripts', project/'xtask', remote, binary):
                path.mkdir(parents=True)
            for name in ('remote.sh', 'machine_config.py', 'machines.json', 'evidence.filter'):
                shutil.copyfile(ROOT/'scripts'/name, project/'scripts'/name)
            shutil.copyfile(ROOT/'scripts/runner-spans.py', project/'scripts/runner-spans.py')
            shutil.copyfile(ROOT/'xtask/report.py', project/'xtask/report.py')
            captured = base/'captured.txt'
            (binary/'ssh').write_text('''#!/usr/bin/env python3
import os, sys
if 'realpath' in sys.argv[-1]:
    print('/home/crab/Projects/AluminOS-build')
else:
    sys.stdin.read()
    with open(os.environ['TEST_CAPTURED'], 'w') as fh:
        fh.write(sys.argv[-1])
''')
            (binary/'rsync').write_text('#!/bin/sh\nexit 0\n')
            for path in binary.iterdir():
                path.chmod(0o755)
            env = {k: v for k, v in os.environ.items() if not k.startswith('ALUMINOS_')}
            env.update(PATH=str(binary) + ':' + env['PATH'], TEST_CAPTURED=str(captured))

            # Mind should not pin CARGO_BUILD_JOBS=4 (6th bash -s arg is empty '').
            res_mind = subprocess.run(
                ['bash', str(project/'scripts/remote.sh'), 'host-test', '--target', 'x86_64'],
                env=env, capture_output=True, text=True,
            )
            self.assertEqual(res_mind.returncode, 0, res_mind.stdout + res_mind.stderr)
            self.assertEqual(shlex.split(captured.read_text())[3 + 5], '')
            if os.uname().machine == 'x86_64':
                self.assertIn('scripts/local-check.sh', res_mind.stderr)

            # spark-3 should also run unthrottled (empty jobs arg).
            res_spark = subprocess.run(
                ['bash', str(project/'scripts/remote.sh'), 'host-test', '--target', 'aarch64'],
                env=env, capture_output=True, text=True,
            )
            self.assertEqual(res_spark.returncode, 0, res_spark.stdout + res_spark.stderr)
            self.assertEqual(shlex.split(captured.read_text())[3 + 5], '')

    def test_local_check_help_and_arch(self):
        help_res = subprocess.run(
            ['bash', str(ROOT/'scripts/local-check.sh'), '--help'],
            capture_output=True, text=True,
        )
        self.assertEqual(help_res.returncode, 0, help_res.stderr)
        self.assertIn('bare-check', help_res.stdout)
        arch_res = subprocess.run(
            ['bash', str(ROOT/'scripts/local-check.sh'), 'arch'],
            capture_output=True, text=True,
        )
        self.assertEqual(arch_res.returncode, 0, arch_res.stdout + arch_res.stderr)
        self.assertIn('arch-check: bootstrap source policy passed', arch_res.stdout)


if __name__ == '__main__': unittest.main()
