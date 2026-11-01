import json
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch
import fixture_admission as fixture


class FixtureAdmission(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory();self.root=Path(self.temp.name);self.addCleanup(self.cleanup)
        self.source=self.root/'source';self.source.mkdir();self.output=self.root/'fresh';self.receipt=self.root/'receipt.json'
        payloads={'arm-notes.txt':b'notes','arm-tone.wav':b'sound','arm-colors.png':b'image',
                  'Source/payload.txt':b'payload','CopyTarget/keep.txt':b'copy','MoveTarget/keep.txt':b'move'}
        assets={'index.html':b'index','assets/desktop-ux.html':b'browser'}
        for name,data in {'backend':b'backend',**{'library/'+k:v for k,v in payloads.items()},**{'dist/client/'+k:v for k,v in assets.items()}}.items():
            path=self.source/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(data)
        inputs={'backend':{'sha256':fixture.sha(self.source/'backend')},'frontend':{'index.html':fixture.sha(self.source/'dist/client/index.html')},
                'standalone_browser':fixture.sha(self.source/'dist/client/assets/desktop-ux.html'),
                'library':{name:fixture.sha(self.source/'library'/name) for name in payloads},'origin':'http://127.0.0.1:32500'}
        fixture.save(self.source/'inputs.json',inputs)
        fixture.save(self.source/'config.json',{'port':32500,'mediaDirs':[{'path':str(self.source/'library'),'name':'Media','editableFolders':fixture.EDITABLE}],'dataPath':str(self.source/'state')})
        fixture.save(self.source/'closed-frontend.json',{'fixture_inputs_sha256':fixture.sha(self.source/'inputs.json'),'served_assets':inputs['frontend']|{'assets/desktop-ux.html':inputs['standalone_browser']}})
        self.inputs_pin=fixture.sha(self.source/'inputs.json');self.closed_pin=fixture.sha(self.source/'closed-frontend.json')
    def cleanup(self):
        for base,dirs,files in os.walk(self.root,followlinks=False):
            Path(base).chmod(0o700)
        self.temp.cleanup()
    def create(self):
        self.result=fixture.create(self.source,self.output,self.receipt,self.root,self.inputs_pin,self.closed_pin)
        self.pin=fixture.sha(self.receipt);return self.result
    def verify(self):return fixture.verify(self.receipt,self.pin,self.root)
    def test_fresh_mutable_is_independent_from_immutable_donor_and_code(self):
        donor=self.source/'library/arm-notes.txt';donor.chmod(0o444);before=donor.read_bytes()
        result=self.create();self.assertTrue(self.verify()['admitted'])
        self.assertEqual(result['paths']['library/arm-notes.txt']['mode'],0o600)
        self.assertEqual(result['paths']['state']['mode'],0o700)
        self.assertEqual(result['paths']['backend']['mode'],0o500)
        for name in ['library/arm-notes.txt','library/Source/payload.txt']:
            self.assertNotEqual((self.output/name).stat().st_ino,(self.source/name).stat().st_ino)
            self.assertEqual((self.output/name).stat().st_nlink,1)
        (self.output/'library/arm-notes.txt').write_bytes(b'changed')
        self.assertEqual(donor.read_bytes(),before);self.assertEqual(donor.stat().st_mode&0o777,0o444)
        with self.assertRaisesRegex(ValueError,'bytes'):self.verify()
    def test_0444_mutable_data_and_missing_read_or_write_reject(self):
        self.create();path=self.output/'library/arm-notes.txt'
        for mode in [0o444,0o400,0o200,0]:
            path.chmod(mode)
            with self.subTest(mode=oct(mode)),self.assertRaises(ValueError):self.verify()
            path.chmod(0o600)
    def test_directory_requires_effective_read_write_traverse(self):
        self.create();path=self.output/'library/CopyTarget'
        for mode in [0o500,0o300,0o600]:
            path.chmod(mode)
            with self.subTest(mode=oct(mode)),self.assertRaises((ValueError,PermissionError)):self.verify()
            path.chmod(0o700)
        with patch.object(fixture.os,'access',return_value=False),self.assertRaisesRegex(ValueError,'effective'):self.verify()
    def test_mutable_payload_hardlinks_and_linked_directories_reject(self):
        self.create();path=self.output/'library/Source/payload.txt';alias=self.root/'alias';os.link(path,alias)
        with self.assertRaisesRegex(ValueError,'hardlink'):self.verify()
        alias.unlink();path.unlink();path.symlink_to(self.source/'library/Source/payload.txt')
        with self.assertRaisesRegex(ValueError,'links'):self.verify()
        path.unlink();path.write_bytes(b'payload');path.chmod(0o600)
        directory=self.output/'library/MoveTarget';shutil.rmtree(directory);directory.symlink_to(self.source/'library/MoveTarget',target_is_directory=True)
        with self.assertRaisesRegex(ValueError,'links'):self.verify()
    def test_immutable_write_mode_extra_paths_state_and_changed_identity_reject(self):
        self.create();asset=self.output/'dist/client/index.html';asset.chmod(0o600)
        with self.assertRaisesRegex(ValueError,'mode'):self.verify()
        asset.chmod(0o400);(self.output/'state/unexpected').mkdir()
        with self.assertRaisesRegex(ValueError,'paths'):self.verify()
        (self.output/'state/unexpected').rmdir()
        data=(self.output/'library/arm-notes.txt').read_bytes();(self.output/'library/arm-notes.txt').rename(self.root/'old-inode')
        (self.output/'library/arm-notes.txt').write_bytes(data);(self.output/'library/arm-notes.txt').chmod(0o600)
        with self.assertRaisesRegex(ValueError,'identity'):self.verify()
    def test_source_and_output_symlinks_hardlinked_donor_wrong_pin_and_existing_reject(self):
        alias=self.root/'donor-alias';os.link(self.source/'library/arm-notes.txt',alias)
        with self.assertRaisesRegex(ValueError,'hardlink'):self.create()
        alias.unlink();self.inputs_pin='0'*64
        with self.assertRaisesRegex(ValueError,'pin'):self.create()
        self.inputs_pin=fixture.sha(self.source/'inputs.json');self.create()
        with self.assertRaisesRegex(ValueError,'never repair'):self.create()
        linked=self.root/'linked';linked.symlink_to(self.source,target_is_directory=True)
        with self.assertRaisesRegex(ValueError,'absolute'):fixture.owned_path(linked,self.root)
    def test_owner_gid_and_receipt_pin_are_checked(self):
        self.create()
        with self.assertRaisesRegex(ValueError,'UID/GID'):fixture.tree(self.output,os.geteuid()+1,os.getegid())
        with self.assertRaisesRegex(ValueError,'UID/GID'):fixture.tree(self.output,os.geteuid(),os.getegid()+1)
        with self.assertRaisesRegex(ValueError,'pin'):fixture.verify(self.receipt,'0'*64,self.root)
    def test_actual_foreign_ownership_when_permitted(self):
        self.create();path=self.output/'library/arm-notes.txt'
        try:os.chown(path,os.geteuid()+1,os.getegid())
        except PermissionError:self.skipTest('allocated unprivileged owner cannot create foreign-UID files; UID/GID mismatch controls executed separately')
        try:
            with self.assertRaisesRegex(ValueError,'UID/GID'):self.verify()
        finally:os.chown(path,os.geteuid(),os.getegid())


if __name__=='__main__':unittest.main()
