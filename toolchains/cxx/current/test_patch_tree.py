import hashlib
import difflib
import io
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from patch_tree import apply_patches
from prepare import retain_previous_engine


class PatchedSource(unittest.TestCase):
    def test_engine_upgrade_preserves_patched_sources_and_cached_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            archive = work / 'ladybird.tar.gz'
            archive.write_bytes(b'old upstream')
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            tree = work / 'ladybird'
            tree.mkdir()
            (tree / '.aluminos-source-sha256').write_text(digest)
            (tree / 'port.cpp').write_text('patched engine')
            retain_previous_engine(work, digest)
            self.assertTrue(tree.is_dir())
            replacement = '1' * 64
            retain_previous_engine(work, replacement)
            retain_previous_engine(work, replacement)
            retained = work / 'retired-sources' / digest
            self.assertEqual((retained / 'ladybird/port.cpp').read_text(), 'patched engine')
            self.assertEqual((retained / archive.name).read_bytes(), b'old upstream')
            self.assertFalse(tree.exists())
            self.assertFalse(archive.exists())

    def test_overlapping_patch_updates_do_not_rewrite_unchanged_outputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            archive = root / 'source.tar'
            original = 'first\nsecond\nthird\n'
            with tarfile.open(archive, 'w') as stream:
                entry = tarfile.TarInfo('source/file.cpp')
                entry.size = len(original)
                stream.addfile(entry, io.BytesIO(original.encode()))
            tree = root / 'prepared'; tree.mkdir()
            first, second = root / 'first.patch', root / 'second.patch'
            def patch(path, before, after):
                path.write_text(''.join(difflib.unified_diff(before.splitlines(True),
                    after.splitlines(True), fromfile='a/file.cpp', tofile='b/file.cpp')))
            intermediate = original.replace('second', 'middle')
            final = intermediate.replace('third', 'last')
            patch(first, original, intermediate)
            patch(second, intermediate, final)
            apply_patches(archive, tree, [first, second])
            output = tree / 'file.cpp'
            timestamp = output.stat().st_mtime_ns
            apply_patches(archive, tree, [first, second])
            self.assertEqual(output.stat().st_mtime_ns, timestamp)
            self.assertEqual(output.read_text(), final)
            updated = intermediate.replace('third', 'updated')
            patch(second, intermediate, updated)
            apply_patches(archive, tree, [first, second])
            self.assertEqual(output.read_text(), updated)
            patch(second, 'does not match\n', 'invalid\n')
            with self.assertRaises(subprocess.CalledProcessError):
                apply_patches(archive, tree, [first, second])
            self.assertEqual(output.read_text(), updated)

    def test_removed_patch_restores_original_and_removes_added_file(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive = root / 'source.tar.gz'
            with tarfile.open(archive, 'w:gz') as tar:
                data = b'original\n'
                info = tarfile.TarInfo('upstream/source.cpp')
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
            tree = root / 'tree'
            tree.mkdir()
            patch = root / 'change.patch'
            patch.write_text('--- a/source.cpp\n+++ b/source.cpp\n@@ -1 +1 @@\n-original\n+changed\n'
                             '--- /dev/null\n+++ b/added.cpp\n@@ -0,0 +1 @@\n+added\n')
            apply_patches(archive, tree, [patch])
            self.assertEqual((tree / 'source.cpp').read_text(), 'changed\n')
            self.assertTrue((tree / 'added.cpp').exists())
            (tree / 'unrelated.cpp').write_text('owned by another generator\n')
            bad = root / 'bad.patch'
            bad.write_text('--- a/source.cpp\n+++ b/source.cpp\n@@ -1 +1 @@\n-does not match\n+bad\n')
            with self.assertRaises(subprocess.CalledProcessError):
                apply_patches(archive, tree, [bad])
            self.assertEqual((tree / 'source.cpp').read_text(), 'changed\n')
            self.assertTrue((tree / 'added.cpp').exists())
            apply_patches(archive, tree, [])
            self.assertEqual((tree / 'source.cpp').read_text(), 'original\n')
            self.assertFalse((tree / 'added.cpp').exists())
            self.assertEqual((tree / 'unrelated.cpp').read_text(), 'owned by another generator\n')
            apply_patches(archive, tree, [])
            self.assertEqual((tree / 'source.cpp').read_text(), 'original\n')


if __name__ == '__main__':
    unittest.main()
