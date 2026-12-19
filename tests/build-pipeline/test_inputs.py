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


class InputsTests(unittest.TestCase):
    def test_desktop_assets_have_authenticated_names(self):
        sys.path.insert(0,str(ROOT/'toolchains/ext4'))
        from browser_volume import desktop_resources
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            (directory/'res').mkdir()
            (directory/'res/font').write_bytes(b'font')
            self.assertEqual(desktop_resources(directory), {'res/font': b'font'})
            (directory/'res/escape').symlink_to(directory/'res/font')
            with self.assertRaises(ValueError):
                desktop_resources(directory)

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
