# SPDX-License-Identifier: GPL-2.0-only
import json
import shutil
import tempfile
import unittest
from pathlib import Path
from prepared import paths,verify,record,SOURCES,RECEIPT,digest

ROOT=Path(__file__).resolve().parents[2]
class PreparedTests(unittest.TestCase):
    def setUp(self):
        # Disposable copies only; do not modify an active build's source cache.
        parent=ROOT/'target/ext4-port';parent.mkdir(parents=True,exist_ok=True)
        self.temp=tempfile.TemporaryDirectory(dir=parent,prefix='receipt-test-')
        self.root=Path(self.temp.name)
        for name in [RECEIPT,*paths()]:
            destination=self.root/name;destination.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(ROOT/name,destination)
    def tearDown(self):self.temp.cleanup()
    def test_unchanged(self):self.assertEqual(verify(self.root),paths())
    def test_each_input_change_is_rejected(self):
        for name in paths():
            path=self.root/name;original=path.read_bytes();path.write_bytes(original+b'\nchanged\n')
            with self.assertRaises(ValueError):verify(self.root)
            path.write_bytes(original)
    def test_missing_generated_file(self):
        (self.root/'target/ext4-port/inode_functions.h').unlink()
        with self.assertRaises(ValueError):verify(self.root)
    def test_incomplete_or_wrong_donor_receipt(self):
        path=self.root/RECEIPT;original=json.loads(path.read_text())
        for key,value in [('version',2),('archive_sha256','0'*64),('linux','wrong'),('files',{})]:
            changed=dict(original);changed[key]=value;path.write_text(json.dumps(changed))
            with self.assertRaises(ValueError):verify(self.root)
    def test_symlink_rejected(self):
        path=self.root/'target/ext4-port/hash.c';data=path.read_bytes();path.unlink()
        other=self.root/'other';other.write_bytes(data);path.symlink_to(other)
        with self.assertRaises(ValueError):verify(self.root)
    def test_record_rejects_changed_donor(self):
        digests={name:digest(self.root/'target/ext4-port/source'/name) for name in SOURCES}
        (self.root/'target/ext4-port/source/fs/ext4/dir.c').write_text('changed')
        with self.assertRaises(ValueError):record(self.root,digests)

if __name__=='__main__':unittest.main()
