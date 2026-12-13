import hashlib
import io
import os
from pathlib import Path
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import prepare
from patch_tree import apply_patches


class PreparedGenerationTimes(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        base = Path(temporary.name)
        self.work = base / 'work'
        self.work.mkdir()
        self.recipe = base / 'toolchains/cxx/current'
        for name in ('native-runtime', 'ipc', 'runtime', 'services'):
            (self.recipe / name).mkdir(parents=True, exist_ok=True)
        for name in ('dependencies.lock', 'data.lock'):
            (self.recipe / name).write_text('')
        (self.recipe / 'services/NativePresentation.h').write_text('overlay')
        icu_patch = base / 'personality/libc/patches/icu-aluminos.patch'
        icu_patch.parent.mkdir(parents=True)
        icu_patch.write_text('--- a/file.c\n+++ b/file.c\n@@ -1 +1 @@\n-before\n+after\n')
        (self.work / 'icu').mkdir()
        (self.work / 'icu/file.c').write_text('after\n')
        self.patch = self.recipe / 'native-runtime.patch'
        self.active = self.work / 'ladybird'
        self.archive = self.work / 'ladybird.tar.gz'

    def generation(self, entries, before, after):
        with tarfile.open(self.archive, 'w:gz') as archive:
            for name, value, mode in entries + [('Services/Compositor/file', b'', 0o644)]:
                member = tarfile.TarInfo('upstream/' + name)
                member.mode = mode
                if isinstance(value, str):
                    member.type = tarfile.SYMTYPE
                    member.linkname = value
                    archive.addfile(member)
                else:
                    member.size = len(value)
                    archive.addfile(member, io.BytesIO(value))
        digest = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        (self.recipe / 'source.lock').write_text(f'{digest} ladybird.tar.gz unused\n')
        self.patch.write_text('--- a/patched.cpp\n+++ b/patched.cpp\n@@ -1 +1 @@\n'
                              f'-{before}\n+{after}\n')

    def run_prepare(self):
        def apply(archive, tree, patches):
            if archive == self.archive:
                apply_patches(archive, tree, patches[:1])

        # Run the production preparation path with one engine patch and no
        # network-fetched Skia dependency.
        with patch.object(prepare, '__file__', str(self.recipe / 'prepare.py')), \
             patch.object(prepare, 'apply_patches', apply), \
             patch.object(prepare, 'prepare_skia_external'):
            self.assertEqual(prepare.prepare(self.work), self.active)

    def test_final_post_patch_tree_across_bump(self):
        first = [('same.h', b'A', 0o644), ('changed.rs', b'A', 0o644),
                 ('patched.cpp', b'first\n', 0o644), ('removed.h', b'r', 0o644),
                 ('tool', b'script', 0o644), ('link', 'same.h', 0o777),
                 ('was-link', 'same.h', 0o777), ('was-file', b'A', 0o644),
                 ('sub', 'Services', 0o777)]
        self.generation(first, 'first', 'final')
        self.run_prepare()
        # A future baseline makes the one-second lower bound deterministic.
        times = (1_550_000_000_123_456_789, 2_500_000_000_987_654_321)
        for path in self.active.rglob('*'):
            os.utime(path, ns=times, follow_symlinks=False)
        second = [('same.h', b'A', 0o644), ('changed.rs', b'B', 0o644),
                  ('patched.cpp', b'second\n', 0o644), ('tool', b'script', 0o755),
                  ('link', 'changed.rs', 0o777), ('was-link', b'A', 0o644),
                  ('was-file', 'same.h', 0o777), ('new.h', b'N', 0o644),
                  ('sub/Compositor/file', b'', 0o644)]
        self.generation(second, 'second', 'final')
        now = 1_800_000_000_123_456_789
        with patch('patch_tree.time.time_ns', return_value=now):
            self.run_prepare()
        for name in ('same.h', 'patched.cpp', 'Services/Compositor/NativePresentation.h'):
            info = (self.active / name).stat()
            self.assertEqual((info.st_atime_ns, info.st_mtime_ns), times, name)
        for name in ('changed.rs', 'tool', 'link', 'was-link', 'was-file'):
            self.assertGreaterEqual((self.active / name).lstat().st_mtime_ns,
                                    times[1] + 1_000_000_000, name)
        for name in ('new.h', 'sub/Compositor/file'):
            self.assertEqual((self.active / name).stat().st_mtime_ns, now)
        self.assertFalse((self.active / 'removed.h').exists())
        self.assertEqual((self.active / 'link').readlink(), Path('changed.rs'))
        self.assertFalse((self.active / 'was-link').is_symlink())
        self.assertTrue((self.active / 'was-file').is_symlink())
        self.assertTrue(stat.S_IMODE((self.active / 'tool').stat().st_mode) & 0o100)
        self.assertEqual((self.active / 'patched.cpp').read_bytes(), b'final\n')

    def test_patch_failure_then_changed_patch_output(self):
        entries = [('patched.cpp', b'original\n', 0o644)]
        self.generation(entries, 'original', 'first')
        self.run_prepare()
        output = self.active / 'patched.cpp'
        baseline = output.stat().st_mtime_ns
        self.generation(entries + [('added', b'', 0o644)], 'missing', 'second')
        with self.assertRaises(subprocess.CalledProcessError):
            self.run_prepare()
        self.assertEqual(output.read_bytes(), b'first\n')
        self.assertEqual(output.stat().st_mtime_ns, baseline)
        self.patch.write_text(self.patch.read_text().replace('-missing', '-original'))
        self.run_prepare()
        self.assertEqual(output.read_bytes(), b'second\n')
        self.assertGreaterEqual(output.stat().st_mtime_ns, baseline + 1_000_000_000)
        baseline = output.stat().st_mtime_ns
        self.run_prepare()
        self.assertEqual(output.stat().st_mtime_ns, baseline)

    def test_stages_local_engine_archive_without_curl(self):
        entries = [('patched.cpp', b'original\n', 0o644)]
        self.generation(entries, 'original', 'staged')
        digest = (self.recipe / 'source.lock').read_text().split()[0]
        cached = self.recipe.parents[2] / 'target/engine-sources' / f'{digest}.tar.gz'
        cached.parent.mkdir(parents=True, exist_ok=True)
        cached.write_bytes(self.archive.read_bytes())
        self.archive.unlink()
        real_run = subprocess.run
        def reject_curl(command, *args, **kwargs):
            if command and command[0] == 'curl':
                raise AssertionError('curl should not run')
            return real_run(command, *args, **kwargs)
        with patch.object(prepare.subprocess, 'run', side_effect=reject_curl):
            self.run_prepare()
        self.assertTrue(self.archive.is_file())
        self.assertEqual((self.active / 'patched.cpp').read_bytes(), b'staged\n')


if __name__ == '__main__':
    unittest.main()
