"""Host-only replay-input regressions; no VM or firmware execution."""
import sys
sys.dont_write_bytecode = True
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import shutil
import subprocess

spec = importlib.util.spec_from_file_location('replay_firmware', Path(__file__).with_name('replay_firmware.py'))
firmware = importlib.util.module_from_spec(spec)
spec.loader.exec_module(firmware)

class ReplayFirmware(unittest.TestCase):
    def test_x86_uses_its_pinned_frozen_template_and_preserves_written_vars(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);boot=root/'run/boot';boot.mkdir(parents=True)
            source=boot.parent/'source'/firmware.X86_TEMPLATE;source.parent.mkdir(parents=True)
            original=Path(__file__).resolve().parents[1]/firmware.X86_TEMPLATE
            shutil.copyfile(original,source)
            (boot/'VARS.fd').write_bytes(b'previous guest writes')
            destination=root/'fresh-x86.fd';firmware.fresh_x86_vars(boot,destination)
            self.assertEqual(hashlib.sha256(destination.read_bytes()).hexdigest(),firmware.X86_VARS_SHA256)
            self.assertEqual((boot/'VARS.fd').read_bytes(),b'previous guest writes')
            self.assertTrue(destination.stat().st_mode&0o200)
            for kind in ['changed','symlink','missing']:
                source.unlink()
                if kind=='changed':source.write_bytes(b'not pinned')
                if kind=='symlink':source.symlink_to(original)
                with self.assertRaises(ValueError):firmware.fresh_x86_vars(boot,root/f'{kind}.fd')
                self.assertFalse((root/f'{kind}.fd').exists())
                if kind=='missing':break
                if kind=='symlink':source.unlink();source.write_bytes(b'remove next iteration')
    def test_replay_helper_imports_leave_no_source_bytecode(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            scripts = Path(__file__).parent
            for name in ['replay_firmware.py', 'test-gpu-mode.py', 'test-browser-mode.py',
                         'test-shell.py', 'shell_oracle.py', 'test-shell-oracle.py']:
                shutil.copyfile(scripts/name, root/name)
            for name in ['test-gpu-mode.py', 'test-browser-mode.py', 'test-shell.py',
                         'test-shell-oracle.py']:
                subprocess.run([sys.executable, '-I', '-c',
                    'import runpy,sys;sys.path.insert(0,sys.argv[1]);'
                    'runpy.run_path(sys.argv[2],run_name="import_probe")',
                    str(root), str(root/name)], check=True)
            self.assertEqual(list(root.rglob('*.pyc')), [])

    def test_uses_frozen_pristine_template_not_previous_guest_variables(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            boot = root/'run/boot'; boot.mkdir(parents=True)
            source = boot.parent/'source'/firmware.TEMPLATE
            source.parent.mkdir(parents=True)
            source.write_bytes(b'pristine fixture variables')
            source.chmod(0o444)
            (boot/'VARS.fd').write_bytes(b'mutated by the previous guest')
            destination = root/'fresh.fd'
            digest = hashlib.sha256(source.read_bytes()).hexdigest()
            firmware.fresh_arm_vars(boot, destination, digest)
            self.assertEqual(destination.read_bytes(), source.read_bytes())
            self.assertEqual((boot/'VARS.fd').read_bytes(), b'mutated by the previous guest')
            self.assertTrue(destination.stat().st_mode & 0o200)
            self.assertEqual(json.loads(destination.with_suffix('.input.json').read_text())['sha256'], digest)
            with self.assertRaises(FileExistsError):
                firmware.fresh_arm_vars(boot, destination, digest)

    def test_missing_changed_or_linked_template_never_falls_back_to_old_vars(self):
        for invalid in ['missing', 'changed', 'symlink']:
            with self.subTest(invalid=invalid), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                boot = root/'run/boot'; boot.mkdir(parents=True)
                data = b'pristine fixture variables'
                (boot/'VARS.fd').write_bytes(data)
                source = boot.parent/'source'/firmware.TEMPLATE
                source.parent.mkdir(parents=True)
                if invalid == 'changed': source.write_bytes(b'different variables')
                if invalid == 'symlink': source.symlink_to(boot/'VARS.fd')
                destination = root/'fresh.fd'
                with self.assertRaises(ValueError):
                    firmware.fresh_arm_vars(boot, destination, hashlib.sha256(data).hexdigest())
                self.assertFalse(destination.exists())

if __name__ == '__main__':
    unittest.main()
