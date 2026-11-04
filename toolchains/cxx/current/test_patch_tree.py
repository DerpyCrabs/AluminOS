import difflib
import io
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from patch_tree import apply_patches


class PatchedSource(unittest.TestCase):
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


if __name__ == '__main__':
    unittest.main()
