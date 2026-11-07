# SPDX-License-Identifier: MIT
import hashlib
import io
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
import browser_volume as volume


class BrowserVolume(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bundle = self.root/'resources.tar'
        self.image = self.root/'root.raw'

    def archive(self, records):
        with tarfile.open(self.bundle, 'w', format=tarfile.USTAR_FORMAT) as archive:
            for name, data, kind in records:
                info = tarfile.TarInfo(name)
                info.type = kind
                info.size = len(data) if kind == tarfile.REGTYPE else 0
                archive.addfile(info, io.BytesIO(data))
        return hashlib.sha256(self.bundle.read_bytes()).hexdigest()

    def test_real_ext4_resources_private_profile_and_independent_validation(self):
        digest = self.archive([('res/html/default.css', b'body{color:blue}', tarfile.REGTYPE),
                               ('res/fonts/font.bin', bytes(range(256))*25, tarfile.REGTYPE)])
        files = volume.create(self.bundle, digest, self.image)
        self.assertEqual(self.image.stat().st_size, 128*1024*1024)
        self.assertEqual(self.image.stat().st_mode & 0o777, 0o600)
        self.assertIn(b'1000', volume.debug(self.image, 'stat /home/browser'))
        # Content and DAC errors must fail independent acceptance, even when
        # e2fsck itself still considers the image structurally sound.
        subprocess.run(['debugfs', '-w', '-R', 'set_inode_field /home/browser mode 040755', str(self.image)], capture_output=True, check=True)
        with self.assertRaisesRegex(ValueError, 'identity/mode'):
            volume.verify(self.image, files)
        subprocess.run(['debugfs', '-w', '-R', 'set_inode_field /home/browser mode 040700', str(self.image)], capture_output=True, check=True)
        subprocess.run(['debugfs', '-w', '-R', 'rm /res/html/default.css', str(self.image)], capture_output=True, check=True)
        with self.assertRaisesRegex(ValueError, 'content mismatch'):
            volume.verify(self.image, files)

    def test_existing_file_and_symlink_are_never_formatted(self):
        digest = self.archive([('res/a', b'x', tarfile.REGTYPE)])
        self.image.write_bytes(b'valuable bytes')
        with self.assertRaises(FileExistsError): volume.create(self.bundle, digest, self.image)
        self.assertEqual(self.image.read_bytes(), b'valuable bytes')
        link = self.root/'alias.raw'
        link.symlink_to(self.image)
        with self.assertRaises(FileExistsError): volume.create(self.bundle, digest, link)
        self.assertEqual(self.image.read_bytes(), b'valuable bytes')

    def test_rejects_untrusted_archive_before_creating_output(self):
        records = [[(name, b'x', tarfile.REGTYPE)] for name in
                   ('/res/a', '../a', 'res/../a', 'res//a', 'res/./a', 'res/a\nb',
                    'res/a b', 'home/a', 'tmp/a', 'lost+found/a')]
        records += [[('res/link', b'', kind)] for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.CHRTYPE)]
        records += [[('res/a', b'x', tarfile.REGTYPE)]*2,
                    [('res/a', b'x', tarfile.REGTYPE), ('res/a/b', b'y', tarfile.REGTYPE)], []]
        for entries in records:
            with self.subTest(entries=entries):
                digest = self.archive(entries)
                with self.assertRaises(ValueError): volume.create(self.bundle, digest, self.image)
                self.assertFalse(self.image.exists())
        self.archive([('res/a', b'x', tarfile.REGTYPE)])
        with self.assertRaisesRegex(ValueError, 'digest'): volume.create(self.bundle, '0'*64, self.image)
        self.assertFalse(self.image.exists())


if __name__ == '__main__': unittest.main()
