#!/usr/bin/env python3
"""Closed native frontend bundle controls; outputs stay in ignored target/."""
import hashlib,importlib.util,json,tempfile,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
spec=importlib.util.spec_from_file_location('derp_bundle',ROOT/'apps/derp/bundle.py');bundle=importlib.util.module_from_spec(spec);spec.loader.exec_module(bundle)
class Bundle(unittest.TestCase):
    def setUp(self):
        (ROOT/'target').mkdir(exist_ok=True);self.temp=tempfile.TemporaryDirectory(prefix='derp-bundle-',dir=ROOT/'target');self.addCleanup(self.temp.cleanup);self.out=Path(self.temp.name);self.assets=self.out/'frontend';self.assets.mkdir();(self.assets/'index.html').write_bytes(b'<html>real copied build</html>');(self.assets/'app.js').write_bytes(b'export const value=1;');self.manifest=self.out/'manifest.json';self.sha=bundle.freeze(self.assets,self.manifest)
    def emit(self):return bundle.emit(self.assets,self.manifest,self.sha,self.out/'table.rs')
    def test_owned_table_matches_authenticated_bytes_and_mime(self):
        result=self.emit();self.assertEqual(result['files'],2);table=(self.out/'table.rs').read_text();self.assertIn('text/javascript',table);self.assertIn('text/html',table)
        copies=sorted((self.out/f'derp-assets-{self.sha}').glob('*.bin'));self.assertEqual([p.read_bytes() for p in copies],[b'export const value=1;',b'<html>real copied build</html>'])
        (self.assets/'app.js').write_bytes(b'changed');self.assertEqual(copies[0].read_bytes(),b'export const value=1;')
    def test_wrong_manifest_and_asset_hash_reject_before_output(self):
        with self.assertRaisesRegex(ValueError,'manifest hash'):bundle.emit(self.assets,self.manifest,'0'*64,self.out/'table.rs')
        (self.assets/'app.js').write_bytes(b'wrong')
        with self.assertRaisesRegex(ValueError,'asset hash'):self.emit()
        self.assertFalse((self.out/'table.rs').exists())
    def test_missing_and_extra_files_reject(self):
        (self.assets/'extra.js').write_bytes(b'extra')
        with self.assertRaisesRegex(ValueError,'exact file set'):self.emit()
        (self.assets/'extra.js').unlink();(self.assets/'app.js').unlink()
        with self.assertRaisesRegex(ValueError,'exact file set'):self.emit()
    def test_file_directory_and_manifest_symlinks_reject(self):
        (self.assets/'app.js').unlink();(self.assets/'app.js').symlink_to(self.assets/'index.html')
        with self.assertRaisesRegex(ValueError,'regular file'):self.emit()
        (self.assets/'app.js').unlink();(self.assets/'app.js').write_bytes(b'export const value=1;');(self.assets/'link').symlink_to(self.out,target_is_directory=True)
        with self.assertRaisesRegex(ValueError,'symlink'):self.emit()
        (self.assets/'link').unlink();link=self.out/'manifest-link.json';link.symlink_to(self.manifest)
        with self.assertRaisesRegex(ValueError,'regular file'):bundle.emit(self.assets,link,self.sha,self.out/'table.rs')
    def test_closed_descriptor_and_wrong_generated_copy_reject(self):
        self.emit();copy=next((self.out/f'derp-assets-{self.sha}').glob('*.bin'));copy.write_bytes(b'wrong')
        with self.assertRaisesRegex(ValueError,'generated asset'):self.emit()
        raw=json.loads(self.manifest.read_text());raw['other']=True;self.manifest.write_text(json.dumps(raw));self.sha=hashlib.sha256(self.manifest.read_bytes()).hexdigest()
        with self.assertRaisesRegex(ValueError,'closed frontend'):self.emit()
if __name__=='__main__':unittest.main()
