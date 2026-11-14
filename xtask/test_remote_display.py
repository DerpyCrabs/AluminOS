"""Remote machine/runtime contracts with mapped transport and real publication."""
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
        self.runners = Path(self.temporary.name)/'runners'
        self.binary = self.root/'bin'
        self.binary.mkdir(parents=True)
        for name in ['scripts/remote.sh', 'xtask/report.py', 'xtask/cpu-profiles.txt', 'scripts/machine.py', 'scripts/runner-spans.py']:
            destination=self.root/name
            destination.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(SOURCE/name,destination)
        self.log=self.root/'calls.jsonl'
        self.env={k:v for k,v in os.environ.items() if not k.startswith('ALUMINOS_')}
        self.env.update(PATH=str(self.binary)+':'+os.environ['PATH'], HOME=str(self.root/'home'),
                        FIXTURE_ROOT=str(self.root),FIXTURE_RUNNERS=str(self.runners),FIXTURE_LOG=str(self.log))
        self.write_tool('hostname', '#!/bin/sh\necho lunarempire\n')
        self.write_tool('uname', '#!/bin/sh\necho x86_64\n')
        self.env['FIXTURE_RSYNC'] = shutil.which('rsync')
        self.assertIsNotNone(self.env['FIXTURE_RSYNC'])
        self.write_tool('rsync', '''#!/usr/bin/env python3
import os, pathlib, subprocess, sys
root = pathlib.Path(os.environ['FIXTURE_RUNNERS'])
def mapped(value):
    if ':' in value and value.split(':', 1)[0] in ('mind', 'spark-2'):
        runner, path = value.split(':', 1)
        prefix = '/home/crab/Projects/AluminOS-build'
        return str(root/runner) + path[len(prefix):] if path.startswith(prefix) else path
    return value
args = [mapped(arg) for arg in sys.argv[1:]]
raise SystemExit(subprocess.run([os.environ['FIXTURE_RSYNC'], *args]).returncode)
''')
        for name, body in {
            'ui/shell-web/build.py': "from pathlib import Path\nPath('target/shell-web/dist').mkdir(parents=True, exist_ok=True)\nPath('target/shell-web/dist/index.html').write_text('shell')\n",
            'toolchains/cxx/current/rebuild-engine.py': "print('/fixture/manifest.json@' + 'a'*64)\n",
        }.items():
            path = self.root/name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body)
        self.write_tool('cargo', '''#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
with open(os.environ['FIXTURE_LOG'],'a') as out:
    out.write(json.dumps({'tool':'cargo','argv':sys.argv[1:],'negative':os.environ.get('ALUMINOS_X86_SMP_NEGATIVE')})+'\\n')
if 'build' in sys.argv:
    fat=Path.cwd()/'target/fixture-image/fat'
    fat.mkdir(parents=True,exist_ok=True)
    (fat/'BOOTX64.EFI').write_text('complete machine image')
    print('FAT directory: '+str(fat))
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
    runner=next(arg for arg in sys.argv[1:] if arg in ('mind','spark-2'))
    root=os.environ['FIXTURE_RUNNERS']+'/'+runner
    os.makedirs(root,exist_ok=True)
    if 'realpath' in sys.argv[-1]:
        print('/home/crab/Projects/AluminOS-build')
    else:
        command=sys.argv[-1].replace('/home/crab/Projects/AluminOS-build',root)
        raise SystemExit(subprocess.run(['bash','-c',command]).returncode)
else:
    args=shlex.split(command)
    runner=next(arg for arg in sys.argv[1:] if arg in ('mind','spark-2'))
    args[args.index('--')+1]=os.environ['FIXTURE_RUNNERS']+'/'+runner
    raise SystemExit(subprocess.run(args,input=sys.stdin.read(),text=True).returncode)
''')

    def test_deploy_excludes_runner_caches_but_retains_nested_source_inputs(self):
        kept = ['Cargo.lock', 'firmware/acpi/artifacts/required.bin',
                'tests/fixtures/artifacts/input', 'tests/fixtures/.cache/input']
        excluded = ['artifacts/reference/cache', '.cache/compiler/cache',
                    'target/debug/cache', 'apps/derp/target/debug/cache']
        for name in kept + excluded:
            path = self.root/name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
        (self.root/'artifacts/reference/link').symlink_to(self.root/'outside-reference')
        result = self.invoke('build', '--machine', 'mind')
        self.assertEqual(result.returncode, 0, result.stderr)
        deployed = self.runners/'spark-2'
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
        published = self.runners/'mind/target/system/mind/fat'
        self.assertTrue(published.is_symlink())
        self.assertEqual((published/'BOOTX64.EFI').read_text(), 'complete machine image')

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

    def test_machine_build_owns_inputs_without_environment_selectors(self):
        result=self.invoke('build','--machine','mind')
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertTrue((self.runners/'mind/target/system/mind/fat/BOOTX64.EFI').is_file())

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
                self.assertEqual(argv[argv.index('--esp')+1],str(self.runners/'mind/target/system/mind/fat'))
                if application == 'vkquake':
                    self.assertEqual(argv[argv.index('--game-assets')+1],str(self.runners/'mind/target/vkquake-port/id1'))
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

    def test_former_build_selectors_are_not_forwarded_and_host_check_without_case(self):
        marker=self.root/'must-not-execute'
        env=self.build_env()
        env['ALUMINOS_SHELL_ASSETS']=f"/runner/assets with spaces/$(touch {marker}) 'quoted'"
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,0,result.stderr)
        remote=[row for row in self.calls('ssh') if any(arg.startswith('bash -s ') for arg in row['argv'])][-1]
        import shlex
        arguments=shlex.split(next(arg for arg in remote['argv'] if arg.startswith('bash -s ')))
        self.assertFalse(any(arg.startswith('ALUMINOS_SHELL_ASSETS=') for arg in arguments))
        self.assertFalse(marker.exists())
        # Empty optional case remains a valid host-only invocation.
        text=(self.root/'scripts/remote.sh').read_text()
        body=text.split("<<'REMOTE'",1)[1].split('\n',1)[1].split('\nREMOTE',1)[0]
        result=subprocess.run(['bash','-s','--',str(self.root),'host-test','aarch64','120'],
                              input=body,text=True,env=self.env,capture_output=True)
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertEqual(self.calls('cargo')[-1]['argv'],['+nightly-2026-10-26','xtask','host-test','--target','aarch64','--timeout','120'])

if __name__=='__main__':unittest.main()
