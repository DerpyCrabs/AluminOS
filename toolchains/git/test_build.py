# SPDX-License-Identifier: MIT
import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import subprocess
import unittest

spec = importlib.util.spec_from_file_location('git_build', Path(__file__).with_name('build.py'))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


class Extraction(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.archive = self.root/'source.tar'
        self.work = self.root/'work'
        self.work.mkdir()

    def pack(self, records):
        with tarfile.open(self.archive, 'w') as tar:
            for name, contents, link in records:
                entry = tarfile.TarInfo(name)
                if link:
                    entry.type = tarfile.SYMTYPE
                    entry.linkname = contents
                    tar.addfile(entry)
                else:
                    data = contents.encode()
                    entry.size = len(data)
                    tar.addfile(entry, io.BytesIO(data))

    def test_reuse_outputs_but_restore_modified_source(self):
        self.pack([('git-2.56.0/main.c', 'source', False), ('git-2.56.0/notes', 'main.c', True)])
        source = m.extract(self.archive, self.work, 'git-2.56.0')
        original = (source/'main.c').stat().st_mtime_ns
        (source/'main.o').write_bytes(b'object')
        m.extract(self.archive, self.work, 'git-2.56.0')
        self.assertEqual(original, (source/'main.c').stat().st_mtime_ns)
        self.assertEqual((source/'notes').read_text(), 'source')
        (source/'main.c').write_text('modified')
        m.extract(self.archive, self.work, 'git-2.56.0')
        self.assertEqual((source/'main.c').read_text(), 'source')
        self.assertEqual((source/'main.o').read_bytes(), b'object')

    def test_path_and_link_escape_rejected(self):
        for record in [('git-2.56.0/../escape', 'bad', False),
                       ('/git-2.56.0/escape', 'bad', False),
                       ('wrong/main.c', 'bad', False),
                       ('git-2.56.0/link', '../../escape', True)]:
            with self.subTest(record=record):
                self.pack([record])
                with self.assertRaises(ValueError): m.extract(self.archive, self.work, 'git-2.56.0')

    def test_existing_symlink_cannot_redirect_source_write(self):
        source = self.work/'git-2.56.0'
        source.mkdir()
        outside = self.root/'outside'; outside.write_text('unchanged')
        (source/'main.c').symlink_to(outside)
        self.pack([('git-2.56.0/main.c', 'replacement', False)])
        with self.assertRaises(ValueError): m.extract(self.archive, self.work, 'git-2.56.0')
        self.assertEqual(outside.read_text(), 'unchanged')

    def test_changed_link_is_not_silently_reused(self):
        source = self.work/'git-2.56.0'
        source.mkdir()
        (source/'notes').symlink_to('old')
        self.pack([('git-2.56.0/notes', 'new', True)])
        with self.assertRaises(ValueError): m.extract(self.archive, self.work, 'git-2.56.0')


class RunnerAdmission(unittest.TestCase):
    def test_wrong_target_case_or_host_rejected_before_ssh(self):
        script = Path(__file__).resolve().parents[2]/'scripts/remote.sh'
        for args in [('--target', 'aarch64'), ('--target', 'x86_64', '--case', 'cxx'),
                     ('--target', 'x86_64', '--runner', 'mind')]:
            with self.subTest(args=args):
                result = subprocess.run(['bash', str(script), 'git-build', *args], capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn('git-build requires', result.stderr)
                self.assertNotIn('Runner:', result.stdout)


if __name__ == '__main__': unittest.main()
