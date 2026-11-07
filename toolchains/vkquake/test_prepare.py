import hashlib
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

from prepare import prepare


class SourceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.archive = self.root/'source.tar'
        self.output = self.root/'source'

    def fixture(self, root='vkQuake-abc', escape=False):
        with tarfile.open(self.archive, 'w') as tar:
            for name in ('Quake/main_sdl.c', 'meson.build', 'LICENSE'):
                entry = tarfile.TarInfo(root+'/'+name)
                data = b'fixture\n'
                entry.size = len(data)
                tar.addfile(entry, io.BytesIO(data))
            if escape:
                entry = tarfile.TarInfo(root+'/escape')
                entry.type = tarfile.SYMTYPE
                entry.linkname = '../../outside'
                tar.addfile(entry)
        return dict(revision='abc', sha256=hashlib.sha256(self.archive.read_bytes()).hexdigest())

    def test_preserves_source_and_license(self):
        prepare(self.archive, self.output, self.fixture())
        self.assertEqual((self.output/'LICENSE').read_bytes(), b'fixture\n')
        self.assertTrue((self.output/'aluminos-source.json').is_file())

    def test_bad_digest_does_not_publish_source(self):
        pin = self.fixture()
        pin['sha256'] = '0'*64
        with self.assertRaisesRegex(ValueError, 'SHA256'):
            prepare(self.archive, self.output, pin)
        self.assertFalse(self.output.exists())

    def test_wrong_root_does_not_publish_source(self):
        with self.assertRaisesRegex(ValueError, 'archive root'):
            prepare(self.archive, self.output, self.fixture(root='different'))
        self.assertFalse(self.output.exists())

    def test_escape_does_not_publish_source(self):
        with self.assertRaises(tarfile.FilterError):
            prepare(self.archive, self.output, self.fixture(escape=True))
        self.assertFalse(self.output.exists())

    def test_existing_source_is_not_overwritten(self):
        pin = self.fixture()
        self.output.mkdir()
        (self.output/'keep').write_text('keep')
        with self.assertRaisesRegex(ValueError, 'already exists'):
            prepare(self.archive, self.output, pin)
        self.assertEqual((self.output/'keep').read_text(), 'keep')


if __name__ == '__main__':
    unittest.main()
