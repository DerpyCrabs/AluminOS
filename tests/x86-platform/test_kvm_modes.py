"""Remote controls for build-only image packaging; never launches a guest."""
import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('kvm_modes', Path(__file__).with_name('kvm_modes.py'))
mode = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mode)


class ImageBoundary(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.invocation = self.root/'invocation'
        fat = self.invocation/'build/x86_64/browser-gpu/fat'
        (fat/'EFI/BOOT').mkdir(parents=True)
        for name in ('kernel', 'limine.conf', 'boot-time', 'https-root.der', 'https-nonce', 'browser-resources.tar', 'EFI/BOOT/BOOTX64.EFI'):
            (fat/name).write_bytes(b'fixture')
        shutil.copyfile(mode.ROOT/'board/qemu-q35/browser-gpu-launch-contract.txt', fat/'launch-contract')
        https = fat.parent/'https'
        https.mkdir()
        for name in ('https-root.der', 'https-nonce'):
            shutil.copyfile(fat/name, https/name)
        for name in ('provenance.txt', 'requested-command.json'):
            (self.invocation/name).write_text('{}')
        (self.invocation/'source-manifest.json').write_text(json.dumps({'files':{'kernel/Cargo.toml':mode.clock_policy.LEGACY_CARGO}}))
        (fat.parent/'build-command.txt').write_text('cargo rustc --target /frozen/x86_64-unknown-none.json --features test-browser-gpu')
        self.image = self.root/'image'
        mode.freeze(self.invocation, self.image)

    def test_frozen_build_has_source_and_closed_image(self):
        manifest = mode.verify_image(self.image)
        self.assertIn('source-manifest.json', manifest['files'])
        self.assertIn('fat/kernel', manifest['files'])
        with self.assertRaises(FileExistsError):
            mode.freeze(self.invocation, self.image)

    def test_fresh_contract_requires_reviewed_sources_and_workspace_gate(self):
        (self.image/'fat/launch-contract').write_bytes((mode.ROOT/'board/qemu-q35/browser-kvm-clock-launch-contract.txt').read_bytes())
        (self.image/'source-manifest.json').write_text(json.dumps({'files':mode.clock_policy.FRESH_PINS}))
        (self.image/'build-command.txt').write_text('cargo --target /frozen/x86_64-unknown-none.json --features test-browser-gpu,test-browser-shell,test-browser-shell-input,native-x86-kvm-wall-clock')
        manifest=json.loads((self.image/'image.json').read_text())
        for name in ('fat/launch-contract','source-manifest.json','build-command.txt'):manifest['files'][name]=mode.sha(self.image/name)
        (self.image/'image.json').write_text(json.dumps(manifest));mode.verify_image(self.image)
        with patch.object(mode.x86,'require_mind_lane'):
            with self.assertRaisesRegex(ValueError,'workspace observation gate'):mode.prepare(self.image,self.root/'out',self.root/'bundle')
        (self.image/'source-manifest.json').write_text(json.dumps({'files':{**mode.clock_policy.FRESH_PINS,'kernel/src/browser_guest.rs':'0'*64}}))
        manifest['files']['source-manifest.json']=mode.sha(self.image/'source-manifest.json');(self.image/'image.json').write_text(json.dumps(manifest))
        with self.assertRaisesRegex(ValueError,'reviewed fresh clock source'):mode.verify_image(self.image)

    def test_changed_missing_extra_and_symlink_entries_rejected(self):
        target = self.image/'fat/kernel'
        original = target.read_bytes()
        target.write_bytes(b'changed')
        with self.assertRaises(ValueError):mode.verify_image(self.image)
        target.unlink()
        with self.assertRaises(ValueError):mode.verify_image(self.image)
        target.write_bytes(original)
        extra = self.image/'extra'
        extra.write_text('extra')
        with self.assertRaises(ValueError):mode.verify_image(self.image)
        extra.unlink()
        extra.symlink_to(target)
        with self.assertRaises(ValueError):mode.verify_image(self.image)

    def test_build_symlinks_and_unaccepted_loader_closure_are_rejected(self):
        source = self.invocation/'build/x86_64/browser-gpu/fat/kernel'
        source.unlink()
        source.symlink_to(self.image/'fat/kernel')
        with self.assertRaises(ValueError):mode.freeze(self.invocation, self.root/'bad-image')
        bundle = self.root/'bundle'
        bundle.mkdir()
        (bundle/'manifest.json').write_text('{}')
        with patch.object(mode.x86, 'require_mind_lane'):
            with self.assertRaisesRegex(ValueError, 'loader/library closure'):
                mode.prepare(self.image, self.root/'out', bundle)
    def test_self_consistent_wrong_contract_or_tls_is_rejected(self):
        for name in ('fat/launch-contract', 'https/https-root.der', 'https/https-nonce'):
            path = self.image/name
            original = path.read_bytes()
            path.write_bytes(b'wrong')
            manifest = json.loads((self.image/'image.json').read_text())
            manifest['files'][name] = mode.sha(path)
            (self.image/'image.json').write_text(json.dumps(manifest))
            with self.assertRaises(ValueError):mode.verify_image(self.image)
            path.write_bytes(original)
            manifest['files'][name] = mode.sha(path)
            (self.image/'image.json').write_text(json.dumps(manifest))

    def test_primary_page_needs_responsive_width_and_height(self):
        spec = importlib.util.spec_from_file_location('primary_modes', mode.ROOT/'scripts/shell_replay.py')
        shell = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(shell)
        pixels = bytearray(100*100*3)
        for x, y, rgb in ((60,24,(180,0,0)), (60,48,(180,0,0)), (60,76,(255,0,0))):
            pixels[(y*100+x)*3:(y*100+x)*3+3] = bytes(rgb)
        self.assertTrue(shell.primary_layout((100,100,pixels), [0,0,100,100]))
        self.assertFalse(shell.primary_layout((100,100,pixels), [0,0,99,100]))
        self.assertFalse(shell.primary_layout((100,100,pixels), [0,0,100,99]))
        pixels[(76*100+60)*3:(76*100+60)*3+3] = b'\0\0\0'
        self.assertFalse(shell.primary_layout((100,100,pixels), [0,0,100,100]))
        self.assertFalse(shell.primary_layout((100,100,pixels[:-1]), [0,0,100,100]))

    def test_only_exact_zero_padded_scanout_rows_are_normalized(self):
        header = b'P6\n3 2\n255\n'
        rows = (bytes(range(9)), bytes(range(9,18)))
        packed = b''.join(rows)
        padded = rows[0]+bytes(3)+rows[1]+bytes(3)
        self.assertEqual(mode.scanout(header+packed), (3,2,packed))
        self.assertEqual(mode.scanout(header+padded), (3,2,packed))
        for bad in (header+padded[:-1], header+padded+b'\0', header+rows[0]+b'\1\0\0'+rows[1]+bytes(3), b'P6\n0 2\n255\n', b'P6\n3 2\n254\n'+padded, header+rows[0]+bytes(7)+rows[1]+bytes(7)):
            with self.assertRaises(ValueError):mode.scanout(bad)


if __name__ == '__main__':
    mode.x86.require_mind_lane()
    unittest.main()
