import hashlib
import json
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'toolchains/cxx'))
import input_cache
spec = importlib.util.spec_from_file_location('browser_inputs', ROOT/'toolchains/cxx/current/freeze.py')
browser = importlib.util.module_from_spec(spec)
spec.loader.exec_module(browser)


class InputsTests(unittest.TestCase):
    def test_real_freezer_reuses_and_repairs_inputs_without_rewriting_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, out = root/'lib.a', root/'cache'
            source.write_bytes(b'validated library')
            row = dict(name='lib.a', kind='archive', source=str(source), sha256=input_cache.digest(source))
            bridge = root/'allocator-bridge.o'
            bridge.write_bytes(b'bridge')
            manifest = root/'manifest.json'
            def freeze():
                manifest.write_text(json.dumps(dict(schema=1, kind='aluminos-current-js-x86_64', inputs=[
                    row, dict(name=bridge.name, source=str(bridge), sha256=input_cache.digest(bridge))])))
                browser.freeze(manifest, input_cache.digest(manifest), out)
            freeze()
            times = {p.name:p.stat().st_mtime_ns for p in out.iterdir()}
            freeze()
            self.assertEqual(times, {p.name:p.stat().st_mtime_ns for p in out.iterdir()})
            (out/'lib.a').chmod(0o644)
            (out/'lib.a').write_bytes(b'corrupt cached library')
            freeze()
            self.assertEqual((out/'lib.a').read_bytes(), source.read_bytes())
            source.write_bytes(b'changed unapproved source')
            with self.assertRaises(ValueError): freeze()
            row['sha256'] = input_cache.digest(source)
            freeze()
            self.assertEqual((out/'lib.a').read_bytes(), source.read_bytes())
            self.assertEqual((out/'lib.a').stat().st_mode & 0o222, 0)

    def test_asset_updates_remove_deleted_files_and_preserve_unchanged(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, out = root/'assets', root/'copy'
            source.mkdir()
            (source/'keep').write_text('same')
            (source/'remove').write_text('old')
            input_cache.tree(source, out)
            before = (out/'keep').stat().st_mtime_ns
            (source/'remove').unlink()
            input_cache.tree(source, out)
            self.assertFalse((out/'remove').exists())
            self.assertEqual(before, (out/'keep').stat().st_mtime_ns)
            (source/'link').symlink_to(source/'keep')
            with self.assertRaises(ValueError): input_cache.tree(source, out)

    def test_rejects_symlink_cache(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'link').symlink_to(root, target_is_directory=True)
            with self.assertRaises(ValueError): input_cache.prepare(root/'link')


if __name__ == '__main__': unittest.main()
