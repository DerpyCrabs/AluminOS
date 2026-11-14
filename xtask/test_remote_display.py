"""Remote machine/runtime contracts: fake transport, Cargo and VFIO only."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SOURCE = Path(__file__).parents[1]

class RemoteCaseTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)/'project'
        self.binary = self.root/'bin'
        self.binary.mkdir(parents=True)
        for name in ['scripts/remote.sh', 'xtask/report.py', 'xtask/cpu-profiles.txt']:
            destination=self.root/name
            destination.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(SOURCE/name,destination)
        self.log=self.root/'calls.jsonl'
        self.env={k:v for k,v in os.environ.items() if not k.startswith('ALUMINOS_')}
        self.env.update(PATH=str(self.binary)+':'+os.environ['PATH'],
                        FIXTURE_ROOT=str(self.root),FIXTURE_LOG=str(self.log))
        self.write_tool('hostname', '#!/bin/sh\necho lunarempire\n')
        self.write_tool('uname', '#!/bin/sh\necho x86_64\n')
        self.write_tool('rsync', '#!/bin/sh\nexit 0\n')
        self.write_tool('cargo', '''#!/usr/bin/env python3
import json,os,sys
with open(os.environ['FIXTURE_LOG'],'a') as out:
    out.write(json.dumps({'tool':'cargo','argv':sys.argv[1:],'negative':os.environ.get('ALUMINOS_X86_SMP_NEGATIVE')})+'\\n')
''')
        self.write_tool('sudo', '''#!/usr/bin/env python3
import json,os,sys
with open(os.environ['FIXTURE_LOG'],'a') as out:
    out.write(json.dumps({'tool':'vfio','argv':sys.argv[1:]})+'\\n')
''')
        self.write_tool('ssh', '''#!/usr/bin/env python3
import json,os,shlex,subprocess,sys
with open(os.environ['FIXTURE_LOG'],'a') as out:
    out.write(json.dumps({'tool':'ssh','argv':sys.argv[1:]})+'\\n')
command=next((arg for arg in sys.argv[1:] if arg.startswith('bash -s ')),None)
if command is None:
    print('/home/crab/Projects/AluminOS-build')
else:
    args=shlex.split(command)
    args[args.index('--')+1]=os.environ['FIXTURE_ROOT']
    raise SystemExit(subprocess.run(args,input=sys.stdin.read(),text=True).returncode)
''')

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
            env = dict({k:v for k,v in os.environ.items() if not k.startswith('ALUMINOS_')}, ALUMINOS_CURRENT_ENGINE='/fixture/manifest.json@'+'a'*64, ALUMINOS_SHELL_ASSETS='/fixture/assets', ALUMINOS_MESA_BUILD='1', ALUMINOS_SKIA_BUILD='1', PATH=str(binary)+':'+os.environ['PATH'],
                       FIXTURE_RSYNC=real_rsync, FIXTURE_PROJECT=str(root), FIXTURE_DEPLOYED=str(deployed))
            result = subprocess.run(['bash', str(root/'scripts/remote.sh'), 'build', '--machine', 'mind'],
                                    env=env, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            for name in kept:
                self.assertEqual((deployed/name).read_text(), name)
            for name in excluded + ['artifacts/reference/link']:
                self.assertFalse(os.path.lexists(deployed/name), name)

    def write_tool(self,name,text):
        path=self.binary/name
        path.write_text(text)
        path.chmod(0o755)

    def calls(self,tool=None):
        rows=[json.loads(line) for line in self.log.read_text().splitlines()] if self.log.exists() else []
        return [row for row in rows if tool is None or row['tool']==tool]

    def invoke(self,*args,env=None):
        return subprocess.run(['bash',str(self.root/'scripts/remote.sh'),*args],env=env or self.env,
                              capture_output=True,text=True)

    def build_env(self):
        return dict(self.env,ALUMINOS_CURRENT_ENGINE='/fixture/manifest.json@'+'a'*64,
                    ALUMINOS_SHELL_ASSETS='/fixture/shell assets',ALUMINOS_MESA_BUILD='1',ALUMINOS_SKIA_BUILD='1')

    def test_machine_build_forwards_only_fixed_composition_and_inert_default(self):
        env=dict(self.build_env(),ALUMINOS_X86_SMP_NEGATIVE='0')
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,0,result.stderr)
        commands=[row for row in self.calls('cargo') if 'xtask' in row['argv']]
        self.assertEqual([row['argv'] for row in commands],[['+nightly-2026-10-26','xtask','build','--machine','mind']])
        self.assertIsNone(commands[0]['negative'])
        self.assertFalse(self.calls('vfio'))
        self.assertTrue(any('spark-2' in row['argv'] for row in self.calls('ssh')))

    def test_old_build_selectors_and_guest_images_rejected_before_ssh(self):
        requests=[('build',),('build','--target','aarch64','--case','display'),
                  ('build','--target','x86_64','--case','browser-nvidia'),
                  ('build','--machine','mind','--case','vkquake'),
                  ('build','--machine','mind','--target','x86_64'),
                  ('build','--machine','spark-3'),('test','--target','aarch64','--case','display'),
                  ('demo',),('run','--target','x86_64','--case','nvidia')]
        for request in requests:
            with self.subTest(request=request):
                before=self.calls()
                result=self.invoke(*request,env=self.build_env())
                self.assertEqual(result.returncode,2,result.stderr)
                self.assertEqual(self.calls(),before)

    def test_machine_build_requires_assets_before_remote_work(self):
        env=self.build_env();env.pop('ALUMINOS_SHELL_ASSETS')
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,2)
        self.assertIn('requires ALUMINOS_SHELL_ASSETS',result.stderr)
        self.assertFalse(self.calls())

    def test_runtime_applications_consume_same_esp_without_build(self):
        for application,flag in [('browser-nvidia','--browser'),('vkquake','--game-assets')]:
            with self.subTest(application=application):
                before=len(self.calls())
                env=dict(self.env,ALUMINOS_VFIO_ESP='/fixture/shared system ESP',ALUMINOS_VKQUAKE_ASSETS='/fixture/quake')
                result=self.invoke('run','--target','x86_64','--case',application,'--timeout','20',env=env)
                self.assertEqual(result.returncode,0,result.stderr)
                rows=self.calls()[before:]
                self.assertFalse(any(row['tool']=='cargo' and 'xtask' in row['argv'] for row in rows))
                vfio=[row for row in rows if row['tool']=='vfio']
                self.assertEqual(len(vfio),1)
                argv=vfio[0]['argv']
                self.assertIn(flag,argv)
                self.assertEqual(argv[argv.index('--esp')+1],env['ALUMINOS_VFIO_ESP'])
                self.assertEqual(argv[argv.index('--seconds')+1],'20')

    def test_read_diagnostic_is_forwarded_as_runtime_request(self):
        for application in ('browser-nvidia','vkquake'):
            before=len(self.calls())
            env=dict(self.env,ALUMINOS_VFIO_ESP='/fixture/shared system ESP',
                     ALUMINOS_VKQUAKE_ASSETS='/fixture/quake',ALUMINOS_EXT4_READ_DIAGNOSTIC='1')
            result=self.invoke('run','--target','x86_64','--case',application,'--timeout','20',env=env)
            self.assertEqual(result.returncode,0,result.stderr)
            rows=self.calls()[before:]
            self.assertFalse(any(row['tool']=='cargo' and 'xtask' in row['argv'] for row in rows))
            vfio=[row for row in rows if row['tool']=='vfio']
            self.assertEqual(len(vfio),1)
            self.assertIn('--ext4-read-diagnostic',vfio[0]['argv'])

    def test_literal_forwarded_assets_and_host_check_without_case(self):
        marker=self.root/'must-not-execute'
        env=self.build_env()
        env['ALUMINOS_SHELL_ASSETS']=f"/runner/assets with spaces/$(touch {marker}) 'quoted'"
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,0,result.stderr)
        remote=[row for row in self.calls('ssh') if any(arg.startswith('bash -s ') for arg in row['argv'])][-1]
        import shlex
        arguments=shlex.split(next(arg for arg in remote['argv'] if arg.startswith('bash -s ')))
        self.assertIn('ALUMINOS_SHELL_ASSETS='+env['ALUMINOS_SHELL_ASSETS'],arguments)
        self.assertFalse(marker.exists())
        # Empty optional case remains a valid host-only invocation.
        text=(self.root/'scripts/remote.sh').read_text()
        body=text.split("<<'REMOTE'",1)[1].split('\n',1)[1].split('\nREMOTE',1)[0]
        result=subprocess.run(['bash','-s','--',str(self.root),'host-test','aarch64','120'],
                              input=body,text=True,env=self.env,capture_output=True)
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertEqual(self.calls('cargo')[-1]['argv'],['+nightly-2026-10-26','xtask','host-test','--target','aarch64','--timeout','120'])

if __name__=='__main__':unittest.main()
