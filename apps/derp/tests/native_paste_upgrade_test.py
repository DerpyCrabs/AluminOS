"""Overlay upgrades reject unknown bytes and resume only exact pinned stages."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('derp_overlay', HERE / 'overlay.py')
overlay = importlib.util.module_from_spec(spec)
spec.loader.exec_module(overlay)
sha = lambda content: hashlib.sha256(content).hexdigest()


class Upgrade(unittest.TestCase):
    def fixture(self, temporary):
        root = Path(temporary)
        reference, here = root / 'reference', root / 'adapter'
        reference.mkdir()
        (reference / 'input.txt').write_text('before\n')
        (here / 'overlays').mkdir(parents=True)
        (here / 'frontend').mkdir()
        for name, destination in overlay.HELPERS.items():
            (here / f'frontend/{name}.ts').write_text('helper\n')
            (reference / destination).parent.mkdir(parents=True, exist_ok=True)
        patch = b'--- a/input.txt\n+++ b/input.txt\n@@ -1 +1 @@\n-before\n+after\n'
        (here / 'overlays/change.patch').write_bytes(patch)
        manifest = {
            'files': ['input.txt'], 'unchanged': {},
            'stages': [{'input.txt': sha(b'before\n')}, {'input.txt': sha(b'after\n')}],
            'patches': ['change.patch'], 'patchHashes': {'change.patch': sha(patch)},
            'helpers': {name: sha(b'helper\n') for name in overlay.HELPERS},
        }
        (here / 'overlays/manifest.json').write_text(json.dumps(manifest))
        return reference, here

    def test_exact_stages_apply_idempotently(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference, here = self.fixture(temporary)
            overlay.apply(reference, here)
            overlay.apply(reference, here)
            self.assertEqual((reference / 'input.txt').read_text(), 'after\n')
            for destination in overlay.HELPERS.values():
                self.assertEqual((reference / destination).read_text(), 'helper\n')

    def test_unknown_helper_is_preserved_before_any_patch(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference, here = self.fixture(temporary)
            helper = reference / next(iter(overlay.HELPERS.values()))
            helper.write_text('unknown')
            with self.assertRaisesRegex(ValueError, 'unexpected existing helper'):
                overlay.apply(reference, here)
            self.assertEqual(helper.read_text(), 'unknown')
            self.assertEqual((reference / 'input.txt').read_text(), 'before\n')

    def test_changed_patch_and_source_are_rejected(self):
        for changed in ['patch', 'source']:
            with self.subTest(changed=changed), tempfile.TemporaryDirectory() as temporary:
                reference, here = self.fixture(temporary)
                path = here / 'overlays/change.patch' if changed == 'patch' else reference / 'input.txt'
                path.write_text('unknown')
                with self.assertRaises(ValueError):
                    overlay.apply(reference, here)
                self.assertEqual(path.read_text(), 'unknown')


if __name__ == '__main__':
    unittest.main()
