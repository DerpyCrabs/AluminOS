"""Remote forwarding fixtures: mock transport, never launch a VM."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

class RemoteCaseTests(unittest.TestCase):
    def test_deploy_excludes_runner_caches_but_retains_nested_source_inputs(self):
        # Exercise the actual wrapper's deployment arguments with real rsync;
        # SSH and the remote Cargo invocation are fixtures and launch no VM.
        real_rsync = shutil.which('rsync')
        self.assertIsNotNone(real_rsync)
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            root, binary, deployed = base/'project', base/'bin', base/'deployed'
            (root/'scripts').mkdir(parents=True)
            binary.mkdir()
            shutil.copyfile(Path(__file__).parents[1]/'scripts/remote.sh', root/'scripts/remote.sh')
            (root/'xtask').mkdir()
            shutil.copyfile(Path(__file__).with_name('report.py'), root/'xtask/report.py')
            shutil.copyfile(Path(__file__).with_name('cpu-profiles.txt'), root/'xtask/cpu-profiles.txt')
            kept = ['Cargo.lock', 'firmware/acpi/artifacts/required.bin',
                    'tests/fixtures/artifacts/input', 'tests/fixtures/.cache/input']
            excluded = ['artifacts/reference/cache', '.cache/compiler/cache',
                        'target/debug/cache', 'apps/derp/target/debug/cache']
            for name in kept + excluded:
                path = root/name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(name)
            # Source deployment must not carry an ignored reference-tree link.
            (root/'artifacts/reference/link').symlink_to(base/'outside-reference')
            ssh = binary/'ssh'
            ssh.write_text('#!/bin/sh\ncat >/dev/null\nprintf "%s\\n" /home/crab/Projects/AluminOS-build\n')
            ssh.chmod(0o755)
            rsync = binary/'rsync'
            rsync.write_text('''#!/usr/bin/env python3
import os, subprocess, sys
if sys.argv[-2] == os.environ['FIXTURE_PROJECT'] + '/':
    subprocess.run([os.environ['FIXTURE_RSYNC'], *sys.argv[1:-1], os.environ['FIXTURE_DEPLOYED'] + '/'], check=True)
''')
            rsync.chmod(0o755)
            env = dict(os.environ, PATH=str(binary)+':'+os.environ['PATH'],
                       FIXTURE_RSYNC=real_rsync, FIXTURE_PROJECT=str(root), FIXTURE_DEPLOYED=str(deployed))
            result = subprocess.run(['bash', str(root/'scripts/remote.sh'), 'build', '--target', 'aarch64', '--case', 'display'],
                                    env=env, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            for name in kept:
                self.assertEqual((deployed/name).read_text(), name)
            for name in excluded + ['artifacts/reference/link']:
                self.assertFalse(os.path.lexists(deployed/name), name)

    def test_remote_body_without_optional_fifth_argument(self):
        # SSH rebuilds a remote shell command and an empty final argument can
        # disappear. Exercise the actual remote body with four arguments.
        text = (Path(__file__).parents[1]/'scripts/remote.sh').read_text()
        body = text.split("<<'REMOTE'", 1)[1].split('\n', 1)[1].split('\nREMOTE', 1)[0]
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root/'xtask').mkdir()
            shutil.copyfile(Path(__file__).with_name('cpu-profiles.txt'), root/'xtask/cpu-profiles.txt')
            binary = root/'bin'
            binary.mkdir()
            cargo = binary/'cargo'
            cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$FIXTURE_LOG"\n')
            cargo.chmod(0o755)
            log = root/'calls'
            env = dict(os.environ, HOME=str(root), PATH=str(binary)+':'+os.environ['PATH'], FIXTURE_LOG=str(log))
            result = subprocess.run(['bash', '-s', '--', str(root), 'test', 'aarch64', '120'],
                                    input=body, text=True, env=env, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('xtask test --target aarch64 --timeout 120', log.read_text())
            self.assertNotIn('--case', log.read_text())

    def test_nvidia_build_requires_shell_assets_before_remote_work(self):
        env=dict(os.environ,ALUMINOS_CURRENT_ENGINE='/fixture/manifest.json@'+'a'*64)
        env.pop('ALUMINOS_SHELL_ASSETS',None)
        result=subprocess.run(['bash',str(Path(__file__).parents[1]/'scripts/remote.sh'),
            'build','--target','x86_64','--case','browser-nvidia'],env=env,capture_output=True,text=True)
        self.assertEqual(result.returncode,2)
        self.assertIn('requires ALUMINOS_SHELL_ASSETS',result.stderr)

    def test_validated_forwarding(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root/'scripts').mkdir()
            script = root/'scripts/remote.sh'
            shutil.copyfile(Path(__file__).parents[1]/'scripts/remote.sh', script)
            (root/'xtask').mkdir()
            shutil.copyfile(Path(__file__).with_name('report.py'), root/'xtask/report.py')
            shutil.copyfile(Path(__file__).with_name('cpu-profiles.txt'), root/'xtask/cpu-profiles.txt')
            binary = root/'bin'
            binary.mkdir()
            ssh = binary/'ssh'
            ssh.write_text('''#!/usr/bin/env python3
import json, os, sys, shlex
from pathlib import Path
if not any(arg == 'bash' or arg.startswith('bash -s ') for arg in sys.argv):
    print('/home/crab/Projects/AluminOS-build')
else:
    with open(os.environ['FIXTURE_LOG'], 'a') as out:
        args=sys.argv[1:]
        start=next(i for i,arg in enumerate(args) if arg == 'bash' or arg.startswith('bash -s '))
        out.write(json.dumps(args[:start]+shlex.split(' '.join(args[start:])))+'\\n')
    text = sys.stdin.read()
    assert 'case_args=(--case "$5")' in text
    assert '"${case_args[@]}"' in text
''')
            ssh.chmod(0o755)
            rsync = binary/'rsync'
            rsync.write_text('#!/bin/sh\nexit 0\n')
            rsync.chmod(0o755)
            log = root/'calls'
            env = dict(os.environ, PATH=str(binary)+':'+os.environ['PATH'], FIXTURE_LOG=str(log), ALUMINOS_CURRENT_ENGINE='/fixture/manifest.json@'+'a'*64)
            import json
            def forwarded():
                args = json.loads(log.read_text().splitlines()[-1])
                return args[args.index('--')+2:][:7]
            for arch, runner in [('aarch64','spark-3'), ('x86_64','mind')]:
                result = subprocess.run(['bash',str(script),'test','--target',arch,'--case','display'],env=env,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                args = json.loads(log.read_text().splitlines()[-1])
                self.assertIn(runner,args)
                self.assertEqual(forwarded(),['test',arch,'120','display','','','0'])
            result = subprocess.run(['bash',str(script),'test','--target','x86_64','--case','cxx'],env=env,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(forwarded(), ['test','x86_64','120','cxx','','','0'])
            result = subprocess.run(['bash',str(script),'demo'],env=env,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(forwarded(), ['demo','x86_64','440','browser','','','0'])
            result = subprocess.run(['bash',str(script),'run','--target','aarch64','--case','browser-speedometer-smp','--pinning','5,6,7,8:9'],env=env,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(forwarded(), ['run','aarch64','120','browser-speedometer-smp','','5,6,7,8:9','0'])
            for case in ['smp-topology','smp-runtime']:
                result = subprocess.run(['bash',str(script),'run','--target','aarch64','--case',case],env=env,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                self.assertEqual(forwarded(), ['run','aarch64','120',case,'','','0'])
                result = subprocess.run(['bash',str(script),'run','--target','x86_64','--case',case],env=env,capture_output=True)
                self.assertEqual(result.returncode,0 if case=='smp-runtime' else 2)
            result = subprocess.run(['bash',str(script),'run','--runner','spark-2','--target','x86_64','--case','ext4-namespace'],env=env,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(forwarded(), ['run','x86_64','120','ext4-namespace','','','0'])
            for cpu_case in (Path(__file__).with_name('cpu-profiles.txt').read_text().splitlines()):
                result=subprocess.run(['bash',str(script),'run','--target','x86_64','--case',cpu_case],env=env,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                self.assertIn('spark-2',json.loads(log.read_text().splitlines()[-1]))
            negative_env = dict(env, ALUMINOS_X86_SMP_NEGATIVE='1')
            result = subprocess.run(['bash',str(script),'run','--target','x86_64','--case','smp-memory'],env=negative_env,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(forwarded(), ['run','x86_64','120','smp-memory','','','1'])
            before = log.read_text()
            for arch,case in [('aarch64','smp-memory'),('x86_64','smp'),('x86_64','pass')]:
                result = subprocess.run(['bash',str(script),'run','--target',arch,'--case',case],env=negative_env,capture_output=True)
                self.assertEqual(result.returncode,2)
                self.assertEqual(log.read_text(),before)

            marker = root/'must-not-execute'
            profile = dict(env, ALUMINOS_SHELL='1', ALUMINOS_DERP_ORIGIN='http://127.0.0.1:31983',
                           ALUMINOS_SHELL_ASSETS=f"/runner/assets with spaces/$(touch {marker})",
                           ALUMINOS_SHELL_COMPILE_COMMANDS="/runner/read-only 'compiler'/commands.json",
                           ALUMINOS_AUDIO_BROWSER_MEMORY='8192', ALUMINOS_AUDIO_PLATFORM='/runner/normal.o@'+'a'*64,
                           ALUMINOS_PAGE_LOAD='1')
            result = subprocess.run(['bash',str(script),'run','--target','aarch64','--case','browser-gpu','--runner','spark-1'],env=profile,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)
            args = json.loads(log.read_text().splitlines()[-1])
            self.assertIn('spark-1',args)
            self.assertEqual(forwarded(), ['run','aarch64','120','browser-gpu','','','0'])
            remote_args = args[args.index('--')+1:]
            remote_args[0] = str(root)
            cargo = binary/'cargo'
            cargo.write_text('''#!/usr/bin/env python3
import json, os
from pathlib import Path
keys=['CARGO_BUILD_JOBS','ALUMINOS_SHELL','ALUMINOS_DERP_ORIGIN','ALUMINOS_SHELL_ASSETS','ALUMINOS_SHELL_COMPILE_COMMANDS','ALUMINOS_AUDIO_BROWSER_MEMORY','ALUMINOS_AUDIO_PLATFORM','ALUMINOS_CURRENT_ENGINE','ALUMINOS_PAGE_LOAD','ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS','ALUMINOS_NATIVE_IDLE_POLICY']
Path(os.environ['PROFILE_LOG']).write_text(json.dumps({key:os.environ.get(key) for key in keys}))
''')
            cargo.chmod(0o755)
            body = script.read_text().split("<<'REMOTE'",1)[1].split('\n',1)[1].split('\nREMOTE',1)[0]
            # Only the wrapper's forwarded values, not parent inheritance, may
            # supply these fields to the real remote shell body.
            remote_env = dict(env, HOME=str(root), PROFILE_LOG=str(root/'profile.json'))
            for name in profile:
                if name.startswith('ALUMINOS_'):
                    remote_env.pop(name,None)
            result = subprocess.run(['bash','-s','--',*remote_args],input=body,text=True,env=remote_env,capture_output=True)
            self.assertEqual(result.returncode,0,result.stderr)
            actual = json.loads((root/'profile.json').read_text())
            self.assertEqual(actual['CARGO_BUILD_JOBS'],'2')
            for name in ['ALUMINOS_SHELL','ALUMINOS_DERP_ORIGIN','ALUMINOS_SHELL_ASSETS','ALUMINOS_SHELL_COMPILE_COMMANDS',
                         'ALUMINOS_AUDIO_BROWSER_MEMORY','ALUMINOS_AUDIO_PLATFORM','ALUMINOS_CURRENT_ENGINE','ALUMINOS_PAGE_LOAD']:
                self.assertEqual(actual[name],profile[name])
            self.assertFalse(marker.exists())
            for value in [None, '0', '1', f'invalid $(touch {marker})']:
                selected=dict(env)
                if value is not None:selected['ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS']=value
                result=subprocess.run(['bash',str(script),'run','--target','aarch64','--case','browser-desktop-media'],env=selected,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                args=json.loads(log.read_text().splitlines()[-1]);remote_args=args[args.index('--')+1:];remote_args[0]=str(root)
                clean=dict(remote_env);clean.pop('ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS',None)
                result=subprocess.run(['bash','-s','--',*remote_args],input=body,text=True,env=clean,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                self.assertEqual(json.loads((root/'profile.json').read_text())['ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS'],value)
                self.assertFalse(marker.exists())
            for value in [None, 'legacy', 'deadline', f'invalid $(touch {marker})']:
                selected=dict(env)
                if value is not None:selected['ALUMINOS_NATIVE_IDLE_POLICY']=value
                result=subprocess.run(['bash',str(script),'run','--target','aarch64','--case','browser-desktop-media'],env=selected,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                args=json.loads(log.read_text().splitlines()[-1]);remote_args=args[args.index('--')+1:];remote_args[0]=str(root)
                clean=dict(remote_env);clean.pop('ALUMINOS_NATIVE_IDLE_POLICY',None)
                result=subprocess.run(['bash','-s','--',*remote_args],input=body,text=True,env=clean,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                self.assertEqual(json.loads((root/'profile.json').read_text())['ALUMINOS_NATIVE_IDLE_POLICY'],value)
                self.assertFalse(marker.exists())
            for case in ['audio','browser-audio','browser-scanout','browser-gpu','browser-gpu-smp','browser-desktop-media',
                         'block','block-ro','block-short-used','block-bad-used-id','block-timeout']:
                result = subprocess.run(['bash',str(script),'run','--target','aarch64','--case',case],env=env,capture_output=True)
                self.assertEqual(result.returncode,0,result.stderr)
                self.assertEqual(forwarded()[3],case)
                for target in ['x86_64','all']:
                    before = log.read_text()
                    result = subprocess.run(['bash',str(script),'build','--target',target,'--case',case],env=env,capture_output=True)
                    admitted = target == 'x86_64' and case not in ['browser-scanout','browser-gpu-smp']
                    self.assertEqual(result.returncode,0 if admitted else 2,result.stderr)
                    if admitted:
                        self.assertEqual(forwarded(), ['build',target,'120',case,'','','0'])
                    else:
                        self.assertEqual(log.read_text(),before)
            before = log.read_text()
            for flags in [('--target','all','--runner','spark-1'),('--target','x86_64','--runner','spark-3'),
                          ('--target','aarch64','--runner','other-host')]:
                result = subprocess.run(['bash',str(script),'build',*flags],env=env,capture_output=True)
                self.assertEqual(result.returncode,2)
                self.assertEqual(log.read_text(),before)
            before = log.read_text()
            for flags in [('--target','all'),('--target','aarch64'),('--case','pass'),('--case','display')]:
                result = subprocess.run(['bash',str(script),'demo',*flags],env=env,capture_output=True)
                self.assertEqual(result.returncode,2)
                self.assertEqual(log.read_text(),before)
            before = log.read_text()
            for flags in [('--case','bogus'),('--case','display;echo BAD'),('--target','spark-1'),('--case','cxx'),('--target','aarch64','--case','cxx')]:
                result = subprocess.run(['bash',str(script),'test',*flags],env=env,capture_output=True)
                self.assertEqual(result.returncode,2)
                self.assertEqual(log.read_text(),before)

if __name__ == '__main__': unittest.main()
