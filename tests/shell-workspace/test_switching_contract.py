import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'scripts'))
import shell_switching as switch


def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()


class Contract(unittest.TestCase):
    def test_published_source_runtime_assets_fixture_pins(self):
        self.assertEqual(switch.SOURCE,'52aa8d8135d6845a9dd652c0bcf4a48066d896fa')
        self.assertEqual(switch.RUNTIME,'cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411')
        self.assertEqual(switch.ASSETS,'4607cb3ddf9872c5f8c17a6703c21fc233045e637e9e764bcb46c2096cf7a401')
        self.assertEqual(switch.FIXTURE,'80a80dc488bcb37148b4c1c5eeeddef9972384f519f18ee8f71f8b8ce3cc9c90')

    def fixture(self,root):
        boot=root/'boot';boot.mkdir();fat=boot/'fat';fat.mkdir()
        for name in switch.REQUIRED_HELPERS:
            file=root/name;file.parent.mkdir(exist_ok=True,parents=True);file.write_text('helper '+name)
        for name in ('kernel','limine.conf','launch-contract','EFI/BOOT/BOOTAA64.EFI','https-root.der','https-nonce','browser-resources.tar'):
            file=fat/name;file.parent.mkdir(exist_ok=True,parents=True);file.write_text('owned '+name)
        (fat/'boot-time').write_bytes((42).to_bytes(8,'little'));(boot/'clock-prelaunch.txt').write_text('window-start=42\n')
        (boot/'command.txt').write_text('owned command');(boot/'https').mkdir();(boot/'https/fixture').write_text('owned fixture')
        (root/'runtime').mkdir();(root/'runtime/descriptor.json').write_text('owned descriptor')
        for name in ('assets.json','source.json','qemu'):(root/name).write_text('owned '+name)
        (root/'elf').write_bytes((fat/'kernel').read_bytes())
        row=lambda name:{'path':str(root/name),'sha256':sha(root/name)}
        data={'schema':1,'source_commit':switch.SOURCE,'idle':'legacy',
            'runtime_descriptor':row('runtime/descriptor.json'),'assets_manifest':row('assets.json'),'source_manifest':row('source.json'),
            'elf':row('elf'),'fat_files':{str(p.relative_to(fat)):sha(p) for p in fat.rglob('*') if p.is_file() and p.name!='boot-time'},
            'runtime_files':{'descriptor.json':sha(root/'runtime/descriptor.json')},
            'helpers':{name:sha(root/name) for name in switch.REQUIRED_HELPERS},'fixture_sha256':sha(root/'xtask/https_fixture.py'),
            'external_files':{str(root/'qemu'):sha(root/'qemu')},'boot_files':{'command.txt':sha(boot/'command.txt'),'https/fixture':sha(boot/'https/fixture')}}
        return boot,data

    def verify(self,root,boot,data):
        path=root/'contract.json';path.write_text(json.dumps(data))
        return switch.validate_contract(root,boot,path,sha(path))

    def test_closed_image_and_helper_set_and_negative_mutations(self):
        cases=('valid','outer-sha','source','idle','descriptor','assets','source-bytes','elf','kernel','extra-fat','helper-set','helper-bytes','runtime','fixture','qemu','command','clock','unknown-field')
        for case in cases:
            with self.subTest(case=case),tempfile.TemporaryDirectory() as directory:
                root=Path(directory);boot,data=self.fixture(root)
                with patch.multiple(switch,RUNTIME=data['runtime_descriptor']['sha256'],ASSETS=data['assets_manifest']['sha256'],FIXTURE=data['fixture_sha256']):
                    if case=='valid':self.assertEqual(self.verify(root,boot,data),data);continue
                    if case=='outer-sha':
                        path=root/'contract.json';path.write_text(json.dumps(data))
                        with self.assertRaisesRegex(ValueError,'SHA mismatch'):switch.validate_contract(root,boot,path,'0'*64)
                        continue
                    if case=='source':data['source_commit']='f'*40
                    if case=='idle':data['idle']='wfi'
                    if case=='descriptor':data['runtime_descriptor']['sha256']='0'*64
                    if case=='assets':data['assets_manifest']['sha256']='0'*64
                    if case=='source-bytes':(root/'source.json').write_text('changed')
                    if case=='elf':(root/'elf').write_text('different ELF')
                    if case=='kernel':(boot/'fat/kernel').write_text('different kernel')
                    if case=='extra-fat':(boot/'fat/unreviewed').write_text('extra')
                    if case=='helper-set':data['helpers'].pop('scripts/shell_switching.py')
                    if case=='helper-bytes':(root/'scripts/shell_switching.py').write_text('changed')
                    if case=='runtime':data['runtime_files']['descriptor.json']='0'*64
                    if case=='fixture':data['fixture_sha256']='0'*64
                    if case=='qemu':(root/'qemu').write_text('different executable')
                    if case=='command':(boot/'command.txt').write_text('different launch')
                    if case=='clock':(boot/'fat/boot-time').write_bytes((41).to_bytes(8,'little'))
                    if case=='unknown-field':data['backend']='unreviewed'
                    with self.assertRaises(ValueError):self.verify(root,boot,data)

    def test_optin_scope_guards_run_before_any_image_or_process(self):
        helper=Path(__file__).resolve().parents[2]/'scripts/test-shell-workspace.py'
        for flags,message in ((['--alt-tab-controls'],'reviewed AltTab contract'),
                (['--alt-tab-controls','--server-controls'],'isolated ARM ShellInput'),
                (['--alt-tab-controls','--cycles','1'],'isolated ARM ShellInput'),
                (['--alt-tab-controls','--target','x86_64'],'isolated ARM ShellInput'),
                (['--alt-tab-controls','--fatal-build13-gdb'],'isolated ARM ShellInput'),
                (['--alt-tab-contract','unused'],'requires explicit gate')):
            result=subprocess.run([sys.executable,'-B',str(helper),'unused','unused-output',*flags],capture_output=True,text=True)
            self.assertNotEqual(result.returncode,0);self.assertIn(message,result.stderr)


if __name__=='__main__':unittest.main()
