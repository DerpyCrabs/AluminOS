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
        deployed = self.runners/'mind'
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

    def test_machine_build_publishes_complete_image(self):
        env=dict(self.build_env(),ALUMINOS_X86_SMP_NEGATIVE='0')
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,0,result.stderr)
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



    def test_former_build_selectors_cannot_execute_shell_substitution(self):
        marker=self.root/'must-not-execute'
        env=self.build_env()
        env['ALUMINOS_SHELL_ASSETS']=f"/runner/assets with spaces/$(touch {marker}) 'quoted'"
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertFalse(marker.exists())

if __name__=='__main__':unittest.main()
