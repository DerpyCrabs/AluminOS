"""Remote machine/runtime contracts with mapped transport and real publication."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SOURCE = Path(__file__).parents[1]

class RemoteMachineTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)/'project'
        self.runners = Path(self.temporary.name)/'runners'
        self.binary = self.root/'bin'
        self.binary.mkdir(parents=True)
        for name in ['scripts/remote.sh', 'xtask/report.py', 'xtask/cpu-profiles.txt', 'scripts/machine.py', 'scripts/machine_config.py', 'scripts/machines.json',
                     'scripts/build_stage.py', 'scripts/runner-spans.py', 'scripts/runtime_diagnostics.py', 'scripts/evidence.filter']:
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
        # Exercise the real publisher and mapped transport with a fixture FAT.
        # The SDK and GPU preflight run in the full system build on the runner.
        machine=self.root/'scripts/machine.py'
        machine.rename(machine.with_name('publisher.py'))
        machine.write_text("""from pathlib import Path
from publisher import MACHINE, configuration, digest_tree, publish_build
import json, os, sys
if sys.argv[1] == "run":
    with open(os.environ["FIXTURE_LOG"], "a") as out:
        print(json.dumps({"tool": "vm", "argv": sys.argv[1:],
                          "pinning": os.environ.get("ALUMINOS_QEMU_PINNING"),
                          "memory": os.environ.get("ALUMINOS_VM_MEMORY_MIB")}), file=out)
    raise SystemExit(0)
assert sys.argv[1:] == ['build', '--machine', MACHINE]
fat=Path('target/fixture-image/fat')
fat.mkdir(parents=True)
(fat/'BOOTX64.EFI').write_text('complete machine image')
publish_build(fat,dict(files=digest_tree(fat),hardware=configuration(MACHINE)))
""")
        self.write_tool('cargo', '#!/bin/sh\nexit 0\n')
        self.write_tool('sudo', '''#!/usr/bin/env python3
import json,os,sys
with open(os.environ['FIXTURE_LOG'],'a') as out:
    out.write(json.dumps({'tool':'sudo','argv':sys.argv[1:]})+'\\n')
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
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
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
        return dict(self.env, ALUMINOS_MESA_BUILD="1")

    def test_machine_build_publishes_complete_image(self):
        env=dict(self.build_env(),ALUMINOS_X86_SMP_NEGATIVE='0')
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,0,result.stdout + result.stderr)
        published = self.runners/'mind/target/system/mind/fat'
        self.assertTrue(published.is_symlink())
        self.assertEqual((published/'BOOTX64.EFI').read_text(), 'complete machine image')

    def test_default_run_uses_the_machine_desktop(self):
        result = self.invoke('run', '--machine', 'mind')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        vm, = self.calls('vm')
        self.assertEqual(vm['argv'], ['run', '--machine', 'mind', '--timeout', '120'])
        self.assertEqual(self.calls('sudo'), [])

    def test_vm_device_and_runtime_arguments_survive_ssh(self):
        options = ['--machine', 'mind', '--timeout', '65']
        for devices in (['--usb-ethernet', '1-2.3', '--gpu', 'nvidia'],
                        ['--boot-media', '/media/My USB', '--gpu', 'virtio'],
                        ['--stress-seed', '42', '--journal-peer', '127.0.0.1:29400', '--gpu', 'virtio']):
            with self.subTest(devices=devices):
                result = self.invoke('run', *options, *devices, '--pinning', '0,1,2,3:4',
                                     env=dict(self.env, ALUMINOS_VM_MEMORY_MIB='8192'))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                vm = self.calls('vm')[-1]
                self.assertEqual(vm['argv'], ['run', *options, *devices])
                self.assertEqual(vm['pinning'], '0,1,2,3:4')
                self.assertEqual(vm['memory'], '8192')
                self.assertEqual(self.calls('sudo'), [])

    def test_physical_verification_uses_the_installer_and_inventory_devices(self):
        physical = json.loads((self.root/'scripts/machines.json').read_text())['mind']['physical']
        result = self.invoke('deploy-physical', '--machine', 'mind', '--verify-only',
                             '--journal-peer', '192.0.2.1:29400')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.calls('vm'), [])
        installer, = self.calls('sudo')
        self.assertEqual(installer['argv'], [
            '-n', 'python3', '-B', 'toolchains/boot/install_physical.py', 'target/system/mind',
            '--esp', physical['esp'], '--ext4', physical['ext4'],
            '--journal-peer', '192.0.2.1:29400', '--verify-only'])

    def test_old_build_selectors_and_guest_images_rejected_before_ssh(self):
        requests=[('run','--machine','mind','--case','browser'),('build',),('build','--target','aarch64','--case','display'),
                  ('build','--target','x86_64','--case','browser-nvidia'),
                  ('build','--machine','mind','--case','intel-offscreen'),
                  ('build','--machine','mind','--target','x86_64'),
                  ('build','--machine','mind','--gpu','intel'),('test','--target','aarch64','--case','display'),
                  ('demo',),('run','--target','x86_64','--case','nvidia')]
        for request in requests:
            with self.subTest(request=request):
                before=self.calls()
                result=self.invoke(*request,env=self.build_env())
                self.assertEqual(result.returncode,2,result.stderr)
                if '--case' in request:
                    self.assertIn('Unknown argument: --case', result.stderr)
                self.assertEqual(self.calls(),before)

    def test_machine_build_owns_inputs_without_environment_selectors(self):
        result=self.invoke('build','--machine','mind')
        self.assertEqual(result.returncode,0,result.stdout + result.stderr)
        self.assertTrue((self.runners/'mind/target/system/mind/fat/BOOTX64.EFI').is_file())



    def test_former_build_selectors_cannot_execute_shell_substitution(self):
        marker=self.root/'must-not-execute'
        env=self.build_env()
        env['ALUMINOS_SHELL_ASSETS']=f"/runner/assets with spaces/$(touch {marker}) 'quoted'"
        result=self.invoke('build','--machine','mind',env=env)
        self.assertEqual(result.returncode,0,result.stdout + result.stderr)
        self.assertFalse(marker.exists())

if __name__=='__main__':unittest.main()
