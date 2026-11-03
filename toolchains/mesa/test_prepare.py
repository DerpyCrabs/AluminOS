import hashlib
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

from prepare import prepare


class Sources(unittest.TestCase):
    def archive(self, root, extra=None):
        path = root / 'source.tar'
        with tarfile.open(path, 'w') as tar:
            for name, data in [('mesa-test/meson.build', b'project'),
                               ('mesa-test/docs/license.rst', b'upstream license')]:
                entry = tarfile.TarInfo(name)
                entry.size = len(data)
                tar.addfile(entry, io.BytesIO(data))
            if extra is not None:
                tar.addfile(extra)
        return path, {'version': 'test', 'sha256': hashlib.sha256(path.read_bytes()).hexdigest()}

    def test_preserves_license_and_refuses_overwrite(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive, pin = self.archive(root)
            output = root / 'source'
            prepare(archive, output, pin)
            self.assertEqual((output / 'docs/license.rst').read_bytes(), b'upstream license')
            with self.assertRaises(ValueError):
                prepare(archive, output, pin)
            self.assertTrue((output / 'aluminos-source.json').is_file())

    def test_bad_hash_does_not_publish(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive, pin = self.archive(root)
            pin['sha256'] = '0' * 64
            with self.assertRaises(ValueError):
                prepare(archive, root / 'source', pin)
            self.assertFalse((root / 'source').exists())

    def test_escaping_link_does_not_publish_or_write_outside(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            link = tarfile.TarInfo('mesa-test/escape')
            link.type = tarfile.SYMTYPE
            link.linkname = '../../escape'
            archive, pin = self.archive(root, link)
            with self.assertRaises(tarfile.FilterError):
                prepare(archive, root / 'source', pin)
            self.assertFalse((root / 'source').exists())
            self.assertFalse((root / 'escape').exists())


if __name__ == '__main__':
    unittest.main()
