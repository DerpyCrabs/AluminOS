"""Target admission and pristine replay inputs; never boots a VM."""
import hashlib, importlib.util, json, os, subprocess, sys, tempfile, unittest
from pathlib import Path
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location('native_platform', Path(__file__).parents[1]/'native_platform.py')
platform = importlib.util.module_from_spec(spec); spec.loader.exec_module(platform)

class Platforms(unittest.TestCase):
    def test_target_and_emulator_must_agree(self):
        platform.validate_replay('aarch64', ['/cache/qemu-system-aarch64', '-accel', 'kvm'])
        platform.validate_replay('x86_64', ['/cache/qemu-system-x86_64', '-accel', 'tcg'])
        for target, args in [('x86_64', ['qemu-system-aarch64', '-accel', 'tcg']),
                             ('aarch64', ['qemu-system-x86_64', '-accel', 'kvm']),
                             ('x86_64', ['qemu-system-x86_64', '-accel', 'kvm']),
                             ('riscv64', ['qemu-system-riscv64', '-accel', 'tcg']),
                             ('x86_64', ['qemu-system-x86_64'])]:
            with self.subTest(target=target, args=args), self.assertRaises(ValueError):
                platform.validate_replay(target, args)
        self.assertEqual(platform.efi('x86_64'), 'BOOTX64.EFI')
        self.assertEqual(platform.board('aarch64'), 'qemu-virt')
        self.assertEqual(platform.board('x86_64'), 'qemu-q35')

    def test_fresh_target_template_preserves_old_vars_and_rejects_bad_inputs(self):
        for target in ('aarch64', 'x86_64'):
            with self.subTest(target=target), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary); boot = root/'run/boot'; boot.mkdir(parents=True)
                old = boot/'VARS.fd'; old.write_bytes(b'previous guest modifications')
                template = boot.parent/'source'/platform.template(target)
                template.parent.mkdir(parents=True); data = b'pristine '+target.encode()
                template.write_bytes(data); digest = hashlib.sha256(data).hexdigest()
                destination = root/'fresh.fd'
                platform.fresh_vars(boot, destination, target, expected_sha256=digest)
                self.assertEqual(destination.read_bytes(), data)
                self.assertEqual(old.read_bytes(), b'previous guest modifications')
                self.assertEqual(json.loads(destination.with_suffix('.input.json').read_text())['target'], target)
                with self.assertRaises(FileExistsError):
                    platform.fresh_vars(boot, destination, target, expected_sha256=digest)
                template.write_bytes(b'wrong')
                with self.assertRaises(ValueError):
                    platform.fresh_vars(boot, root/'wrong.fd', target, expected_sha256=digest)
                template.unlink(); template.symlink_to(old)
                with self.assertRaises(ValueError):
                    platform.fresh_vars(boot, root/'symlink.fd', target, expected_sha256=digest)
                template.unlink()
                with self.assertRaises(ValueError):
                    platform.fresh_vars(boot, root/'missing.fd', target, expected_sha256=digest)

    def test_actual_launcher_forwards_x86_and_removes_arm_candidate(self):
        root = Path(__file__).resolve().parents[3]
        (root/'target').mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root/'target', prefix='native-platform-') as temporary:
            directory = Path(temporary); binary = directory/'bin'; binary.mkdir()
            cargo = binary/'cargo'
            cargo.write_text('#!/usr/bin/env python3\nimport json,os,sys\n'
                             'from pathlib import Path\n'
                             'Path(os.environ["NATIVE_CAPTURE"]).write_text(json.dumps({"args":sys.argv[1:],"candidate":os.environ.get("ALUMINOS_ARM_BROWSER_CANDIDATE"),"x86_candidate":os.environ.get("ALUMINOS_X86_BROWSER_CANDIDATE"),"x86_store":os.environ.get("ALUMINOS_X86_TRIAL_STORE"),"entry_root":os.environ.get("ALUMINOS_X86_CXX_ENTRY_ROOT"),"bridge":os.environ.get("ALUMINOS_X86_CXX_BRIDGE_OBJECT")}))\n'
                             'sys.exit(9)\n')
            cargo.chmod(0o755); output = directory/'run'; capture = directory/'captured.json'
            entry = directory/'original closure'; entry.mkdir()
            bridge = entry/'allocator-bridge.o'; bridge.write_bytes(b'transport fixture; never linked')
            result = subprocess.run([sys.executable, str(root/'apps/derp/run_native.py'), str(output),
                                     '--target', 'x86_64', '--timeout', '1'], capture_output=True, text=True,
                                    env=dict(os.environ, PATH=str(binary)+os.pathsep+os.environ['PATH'],
                                             NATIVE_CAPTURE=str(capture), ALUMINOS_ARM_BROWSER_CANDIDATE='wrong-ambient-arm-pin',
                                             ALUMINOS_X86_BROWSER_CANDIDATE='unaccepted-ambient-x86-candidate',
                                             ALUMINOS_X86_TRIAL_STORE='/unaccepted/ambient/store',
                                             ALUMINOS_X86_CXX_ENTRY_ROOT=str(entry), ALUMINOS_X86_CXX_BRIDGE_OBJECT=str(bridge)))
            self.assertNotEqual(result.returncode, 0) # Fixture Cargo never launches a guest.
            actual = json.loads(capture.read_text())
            self.assertEqual(actual['args'], ['+nightly-2026-10-26','xtask','run','--target','x86_64','--case','browser-gpu','--timeout','1'])
            self.assertIsNone(actual['candidate'])
            self.assertIsNone(actual['x86_candidate'])
            self.assertIsNone(actual['x86_store'])
            self.assertEqual(actual['entry_root'], str(entry))
            self.assertEqual(actual['bridge'], str(bridge))
            self.assertEqual(json.loads((output/'command.json').read_text())['target'], 'x86_64')
            self.assertFalse(json.loads((output/'result.json').read_text())['launch'])

    def test_actual_launcher_uses_only_explicit_arm_candidate_and_retains_default(self):
        root=Path(__file__).resolve().parents[3]
        with tempfile.TemporaryDirectory(dir=root/'target',prefix='native-candidate-') as temporary:
            directory=Path(temporary);binary=directory/'bin';binary.mkdir();capture=directory/'capture.json'
            cargo=binary/'cargo';cargo.write_text('#!/usr/bin/env python3\nimport os,json\nfrom pathlib import Path\nPath(os.environ["NATIVE_CAPTURE"]).write_text(json.dumps({"candidate":os.environ.get("ALUMINOS_ARM_BROWSER_CANDIDATE"),"store":os.environ.get("ALUMINOS_ARM_TRIAL_STORE")}))\nraise SystemExit(9)\n');cargo.chmod(0o755)
            default='osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'
            custom='presentationhandoff01@55c3eb4425b5b7a98f0ef921a54b381af95e6fe924480dbffdd8bab1346ea0e4'
            env=dict(os.environ,PATH=str(binary)+os.pathsep+os.environ['PATH'],NATIVE_CAPTURE=str(capture),ALUMINOS_ARM_BROWSER_CANDIDATE='ambient-unaccepted',ALUMINOS_ARM_TRIAL_STORE=str(directory/'read-only-store'))
            # This transport control stops at mock Cargo; simulate only the
            # launcher's ARM host admission so it also runs on the mind runner.
            program='import os,runpy,sys; host=os.uname(); os.uname=lambda:os.uname_result((*host[:4],"aarch64")); sys.argv=sys.argv[1:]; runpy.run_path(sys.argv[0],run_name="__main__")'
            for index,candidate in enumerate((None,custom)):
                output=directory/str(index);command=[sys.executable,'-c',program,str(root/'apps/derp/run_native.py'),str(output),'--timeout','1']
                if candidate:command+=['--candidate',candidate]
                result=subprocess.run(command,capture_output=True,text=True,env=env);self.assertNotEqual(result.returncode,0)
                self.assertTrue(capture.exists(),result.stderr)
                self.assertEqual(json.loads(capture.read_text()),{'candidate':candidate or default,'store':str(directory/'read-only-store')})
                self.assertEqual(json.loads((output/'command.json').read_text())['candidate'],candidate or default)
            for target,candidate in [('aarch64','missing-hash'),('aarch64','id@'+'A'*64),('x86_64',custom)]:
                capture.unlink(missing_ok=True);output=directory/'rejected'
                result=subprocess.run([sys.executable,str(root/'apps/derp/run_native.py'),str(output),'--target',target,'--candidate',candidate],capture_output=True,text=True,env=env)
                self.assertNotEqual(result.returncode,0);self.assertFalse(capture.exists());self.assertFalse(output.exists())

    def test_x86_start_never_requires_unavailable_arm_entry_observation(self):
        self.assertTrue(platform.initial_document_ready('x86_64','', 'DERP GET /desktop status=200\n'))
        self.assertFalse(platform.initial_document_ready('aarch64','', 'DERP GET /desktop status=200\n'))
        self.assertTrue(platform.initial_document_ready('aarch64','"readyState":"complete"', ''))
        for response in ('', 'DERP GET /desktop status=500\n', 'DERP GET /desktop-other status=200\n'):
            self.assertFalse(platform.initial_document_ready('x86_64','"readyState":"complete"',response))

    def test_scanout_geometry_requires_current_public_viewport_and_scales_real_input(self):
        for width,height in ((1024,768),(1280,800),(1920,1080)):
            serial=f'output-mode width={width} height={height}\nShell viewport view=2 width={width} height={height}\n'
            self.assertTrue(platform.display_ready(width,height,serial))
            self.assertEqual(platform.pointer(width-1,height-1,width,height),(32767,32767))
            self.assertEqual(platform.pointer(0,0,width,height),(0,0))
            self.assertFalse(platform.display_ready(width,height,serial+'Shell viewport view=2 width=640 height=480\n'))
            self.assertFalse(platform.display_ready(width,height,''))
        self.assertLess(platform.pointer(500,300,1920,1080)[0],platform.pointer(500,300,1024,768)[0])
        with self.assertRaises(ValueError):platform.pointer(1024,50,1024,768)
        self.assertFalse(platform.display_ready(1280,720,'Shell viewport view=2 width=1280 height=720\n'))

    def test_pins_match_both_committed_launch_contracts(self):
        root = Path(__file__).resolve().parents[3]
        for target in ('aarch64', 'x86_64'):
            contract = (root/'board'/platform.board(target)/'browser-gpu-launch-contract.txt').read_text()
            self.assertIn(platform.vars_sha256(target), contract)
        with self.assertRaises(ValueError): platform.template('x86')

class NativeInputs(unittest.TestCase):
    def test_actual_launcher_authenticates_explicit_bundles_and_clears_ambient_inputs(self):
        root=Path(__file__).resolve().parents[3];(root/'target').mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root/'target',prefix='native-inputs-') as temporary:
            directory=Path(temporary);binary=directory/'bin';binary.mkdir();capture=directory/'capture.json';cargo=binary/'cargo';cargo.write_text('#!/usr/bin/env python3\nimport os,json\nfrom pathlib import Path\nPath(os.environ["NATIVE_CAPTURE"]).write_text(json.dumps({k:v for k,v in os.environ.items() if k.startswith("ALUMINOS_DERP_")}))\nraise SystemExit(9)\n');cargo.chmod(0o755)
            def bundle(name,filename):
                assets=directory/name;assets.mkdir();(assets/filename).write_bytes(b'authenticated');manifest=directory/(name+'.json');manifest.write_text(json.dumps({'version':1,'files':{filename:hashlib.sha256(b'authenticated').hexdigest()}}));return [str(assets),str(manifest),hashlib.sha256(manifest.read_bytes()).hexdigest()]
            frontend=bundle('frontend','index.html');library=bundle('library','note.txt');native=['--native-assets',frontend[0],'--native-manifest',frontend[1],'--native-sha256',frontend[2]];files=['--native-library',library[0],'--library-manifest',library[1],'--library-sha256',library[2]]
            env=dict(os.environ,PATH=str(binary)+os.pathsep+os.environ['PATH'],NATIVE_CAPTURE=str(capture),ALUMINOS_DERP_ASSETS='unaccepted-ambient',ALUMINOS_DERP_LIBRARY='unaccepted-ambient');program='import os,runpy,sys; host=os.uname(); os.uname=lambda:os.uname_result((*host[:4],"aarch64")); sys.argv=sys.argv[1:]; runpy.run_path(sys.argv[0],run_name="__main__")'
            for index,flags in enumerate(([],native,native+files)):
                capture.unlink(missing_ok=True);output=directory/str(index);result=subprocess.run([sys.executable,'-c',program,str(root/'apps/derp/run_native.py'),str(output),'--timeout','1',*flags],capture_output=True,text=True,env=env);self.assertNotEqual(result.returncode,0);self.assertTrue(capture.exists(),result.stderr);actual=json.loads(capture.read_text());self.assertNotIn('unaccepted-ambient',actual.values());receipt=json.loads((output/'command.json').read_text())['native_inputs'];self.assertEqual('frontend' in receipt,bool(flags));self.assertEqual('library' in receipt,index==2)
                if flags:self.assertEqual(actual['ALUMINOS_DERP_ASSET_SHA256'],frontend[2])
                if index==2:self.assertEqual(actual['ALUMINOS_DERP_LIBRARY_SHA256'],library[2])
            for index,flags in enumerate((native[:-2],files,native+files[:-1]+['0'*64])):
                capture.unlink(missing_ok=True);output=directory/('reject'+str(index));result=subprocess.run([sys.executable,'-c',program,str(root/'apps/derp/run_native.py'),str(output),*flags],capture_output=True,text=True,env=env);self.assertNotEqual(result.returncode,0);self.assertFalse(capture.exists(),result.stderr);self.assertFalse(output.exists())
if __name__ == '__main__': unittest.main()
