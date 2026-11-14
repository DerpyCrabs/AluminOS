"""Focused harness contract checks; run only on an isolated Spark checkout."""
import json
import os
from pathlib import Path
import shlex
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

    def test_sdk_has_no_retired_engine_and_dependency_sources_exist(self):
        native = (ROOT/'toolchains/cxx/native-prepare.py').read_text()
        self.assertNotIn("'ladybird'", native)
        self.assertNotIn('ladybird.tar.gz', (ROOT/'toolchains/cxx/artifacts.lock').read_text())
        for name in ('native.sh', 'entry.sh', 'dependencies.sh'):
            source = (ROOT/'toolchains/cxx'/name).read_text()
            self.assertNotIn('Meta/Lagom', source)
            self.assertNotIn('197c851802f23cf956800d8dfe5083e18a424490', source)
        import re
        source = (ROOT/'toolchains/cxx/dependencies.sh').read_text()
        includes = re.findall(r'source "\$here/([^"\n]+)"', source)
        self.assertIn('image-dependencies.sh', includes)
        for name in includes:
            self.assertTrue((ROOT/'toolchains/cxx'/name).is_file(), name)
        self.assertIn('build_webp()', (ROOT/'toolchains/cxx/image-dependencies.sh').read_text())

    def test_remote_shell_input_selector_is_forwarded_literally(self):
        # Exercise the real outer wrapper without opening SSH or running Cargo.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'xtask').mkdir()
            (root/'xtask/cpu-profiles.txt').write_bytes((ROOT/'xtask/cpu-profiles.txt').read_bytes())
            binary = root / 'bin'
            binary.mkdir()
            ssh = binary / 'ssh'
            ssh.write_text('''#!/usr/bin/env python3
import json, os, sys
if 'realpath' in sys.argv[-1]:
    print('/home/crab/Projects/AluminOS-build')
else:
    with open(os.environ['FORWARD_CALL'], 'w') as stream:
        json.dump({'args': sys.argv[1:], 'body': sys.stdin.read()}, stream)
''')
            ssh.chmod(0o755)
            rsync = binary / 'rsync'
            rsync.write_text('#!/bin/sh\nexit 0\n')
            rsync.chmod(0o755)
            for selector in (None, '1', 'invalid selector'):
                env = {key:value for key,value in os.environ.items() if not key.startswith('ALUMINOS_')}
                env.update(PATH=str(binary)+':'+os.environ['PATH'], FORWARD_CALL=str(root/'call'), ALUMINOS_SHELL='1',
                           ALUMINOS_CURRENT_ENGINE='/fixture/manifest.json@'+'a'*64)
                if selector is not None:
                    env['ALUMINOS_SHELL_INPUT'] = selector
                result = subprocess.run(['bash', str(ROOT/'scripts/remote.sh'), 'build', '--target', 'aarch64', '--case', 'browser-gpu'], env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                call = json.loads((root/'call').read_text())
                settings = shlex.split(call['args'][-1])
                forwarded = [item for item in settings if item.startswith('ALUMINOS_SHELL_INPUT=')]
                self.assertEqual(forwarded, [] if selector is None else ['ALUMINOS_SHELL_INPUT='+selector])
                self.assertIn('ALUMINOS_SHELL=1', settings)

    def test_build_environment_and_provision_order(self):
        source = (ROOT / 'xtask/src/main.rs').read_text()
        self.assertIn('cmd.env("ALUMINOS_BROWSER_INPUTS", inputs.join("browser-inputs"))', source)
        self.assertIn('toolchains/cxx/current/freeze.py', source)
        for retired in ('toolchains/cxx/browser-inputs.py', 'toolchains/cxx/arm-activation/browser-inputs.py'):
            self.assertNotIn(retired, source)
            self.assertFalse((ROOT/retired).exists())
        self.assertLess(source.index('toolchains/cxx/current/freeze.py'), source.index('let _fat=build(&source'))
        self.assertIn('fs::hard_link(fat.join("kernel"), invocation.join("browser-kernel.elf"))', source)
        self.assertIn('root.join("target/system/mind/build")', source)
        self.assertIn('invocation.join("browser-kernel.sha256")', source)
        self.assertIn('image_files.push(fat.join("browser-resources.tar"))', source)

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

    def test_remote_forwarding_and_target_rejection(self):
        source = (ROOT / 'scripts/remote.sh').read_text()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'xtask').mkdir()
            (root/'xtask/cpu-profiles.txt').write_bytes((ROOT/'xtask/cpu-profiles.txt').read_bytes())
            binary = root / 'bin'
            binary.mkdir()
            cargo = binary / 'cargo'
            cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$CALLS"\n')
            cargo.chmod(0o755)
            env = {key:value for key,value in os.environ.items() if not key.startswith('ALUMINOS_')}
            env.update(HOME=str(root), PATH=str(binary)+':'+os.environ['PATH'], CALLS=str(root/'calls'))
            body = source.split("<<'REMOTE'", 1)[1].split('\n', 1)[1].split('\nREMOTE', 1)[0]
            result = subprocess.run(['bash', '-s', '--', str(root), 'build', 'aarch64', '120', 'browser-gpu'], input=body, text=True, env=env, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('xtask build --target aarch64 --timeout 120 --case browser-gpu', (root/'calls').read_text())
            for args, error in ((['build','--target','invalid'], 'Invalid target'), (['run','--target','all','--case','pass'], 'run requires one explicit')):
                result = subprocess.run(['bash', str(ROOT/'scripts/remote.sh'), *args], env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn(error, result.stderr)

if __name__ == '__main__':
    unittest.main()
