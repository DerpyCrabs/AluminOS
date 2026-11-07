# SPDX-License-Identifier: MIT
import hashlib
import io
from pathlib import Path
import subprocess
import sqlite3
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

    def test_profile_oracle_requires_real_database_and_private_directory(self):
        digest = self.archive([('res/a', b'x', tarfile.REGTYPE)])
        volume.create(self.bundle, digest, self.image)
        with self.assertRaisesRegex(ValueError, 'profile identity'):
            volume.verify_profile(self.image)
        for path in ('/home/browser/profiles', '/home/browser/profiles/browser'):
            for command in ('mkdir '+path, 'set_inode_field '+path+' uid 1000',
                            'set_inode_field '+path+' gid 1000', 'set_inode_field '+path+' mode 040700'):
                volume.run(['debugfs', '-w', '-R', command, str(self.image)])
        with self.assertRaisesRegex(ValueError, 'SQLite storage'):
            volume.verify_profile(self.image)
        database = self.root/'profile.db'
        connection = sqlite3.connect(database)
        connection.executescript('CREATE TABLE Cookies(name,value,domain,path,secure,http_only,persistent); CREATE TABLE WebStorage(storage_endpoint,storage_key,bottle_key,bottle_value); CREATE TABLE HSTSPolicies(domain,include_sub_domains);')
        nonce='b'*32
        connection.execute('INSERT INTO WebStorage VALUES(?,?,?,?)',(2,'https://aluminos.test','aluminos.ext4.restart',nonce))
        connection.executemany('INSERT INTO Cookies VALUES(?,?,?,?,?,?,?)',[(name,nonce,'aluminos.test','/',1,hidden,1) for name,hidden in [('client_token',0),('server_token',1)]])
        connection.execute("INSERT INTO HSTSPolicies VALUES('aluminos.test',1)")
        connection.commit()
        connection.close()
        volume.run(['debugfs', '-w', '-R', f'write {database} /home/browser/profiles/browser/Storage.db', str(self.image)])
        volume.verify_profile(self.image,nonce)
        with self.assertRaisesRegex(ValueError,'localStorage mismatch'):volume.verify_profile(self.image,'c'*32)
        volume.verify_profile(self.image)
        volume.run(['debugfs', '-w', '-R', 'set_inode_field /home/browser/profiles/browser mode 040755', str(self.image)])
        with self.assertRaisesRegex(ValueError, 'profile identity'):
            volume.verify_profile(self.image)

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
