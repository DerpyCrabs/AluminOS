#!/usr/bin/env python3
"""Closed native frontend bundle controls; outputs stay in ignored target/."""
import hashlib,importlib.util,json,os,subprocess,tempfile,unittest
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
class LibraryBundle(unittest.TestCase):
    def setUp(self):
        (ROOT/'target').mkdir(exist_ok=True);self.temp=tempfile.TemporaryDirectory(prefix='derp-library-',dir=ROOT/'target');self.addCleanup(self.temp.cleanup);self.out=Path(self.temp.name);self.root=self.out/'library';self.root.mkdir();(self.root/'notes.txt').write_bytes(b'actual native data');(self.root/'nested').mkdir();(self.root/'nested'/'雪.wav').write_bytes(b'RIFF');self.manifest=self.out/'library.json';self.sha=bundle.freeze(self.root,self.manifest,library=True)
    def emit(self):return bundle.emit(self.root,self.manifest,self.sha,self.out/'library.rs',library=True)
    def test_separate_owned_files_without_frontend_index(self):
        result=self.emit();self.assertEqual(result['files'],2);table=(self.out/'library.rs').read_text();self.assertIn('pub const FILES:',table);self.assertNotIn('pub const ASSETS:',table);self.assertIn('/nested/雪.wav',table)
        with self.assertRaisesRegex(ValueError,'index.html'):bundle.inventory(self.root)
        self.assertEqual(len(list((self.out/f'derp-library-{self.sha}').glob('*.bin'))),2)
    def test_wrong_hash_missing_extra_and_symlink_rejected(self):
        with self.assertRaisesRegex(ValueError,'manifest hash'):bundle.emit(self.root,self.manifest,'0'*64,self.out/'bad.rs',library=True)
        (self.root/'extra').write_bytes(b'x')
        with self.assertRaisesRegex(ValueError,'exact file set'):self.emit()
        (self.root/'extra').unlink();(self.root/'notes.txt').unlink()
        with self.assertRaisesRegex(ValueError,'exact file set'):self.emit()
        (self.root/'notes.txt').symlink_to(self.root/'nested'/'雪.wav')
        with self.assertRaisesRegex(ValueError,'regular file'):self.emit()
    def test_duplicate_escape_root_and_special_path_descriptors_reject(self):
        raw=self.manifest.read_text();name='notes.txt';value=json.loads(raw)['files'][name];self.manifest.write_text('{"version":1,"files":{"notes.txt":"'+value+'","notes.txt":"'+value+'"}}');self.sha=bundle.digest(self.manifest.read_bytes())
        with self.assertRaisesRegex(ValueError,'duplicate'):self.emit()
        for path in ['../escape','/root','nested/../escape','nested//escape']:
            self.manifest.write_text(json.dumps({'version':1,'files':{path:value}}));self.sha=bundle.digest(self.manifest.read_bytes())
            with self.assertRaisesRegex(ValueError,'exact file set'):self.emit()
        (self.root/'bad?name').write_bytes(b'x')
        with self.assertRaisesRegex(ValueError,'unsupported asset path'):bundle.freeze(self.root,self.out/'bad.json',library=True)
    def test_changed_payload_and_generated_copy_rejected(self):
        self.emit();copy=next((self.out/f'derp-library-{self.sha}').glob('*.bin'));copy.write_bytes(b'wrong')
        with self.assertRaisesRegex(ValueError,'generated asset'):self.emit()
        (self.root/'notes.txt').write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError,'asset hash'):self.emit()
class KernelLibraryInputs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        (ROOT/'target').mkdir(exist_ok=True);cls.temp=tempfile.TemporaryDirectory(prefix='derp-library-build-',dir=ROOT/'target');cls.out=Path(cls.temp.name);cls.binary=cls.out/'build-library';source=(ROOT/'kernel/build.rs').read_text();function=source[source.index('fn derp_library(){'):];driver=cls.out/'driver.rs';driver.write_text('use std::{env,fs,path::PathBuf};\nfn main(){derp_library()}\n'+function)
        result=subprocess.run([str(Path.home()/'.cargo/bin/rustc'),'+nightly-2026-10-26','--edition','2024',str(driver),'-o',str(cls.binary)],capture_output=True,text=True);assert result.returncode==0,result.stderr
    @classmethod
    def tearDownClass(cls):cls.temp.cleanup()
    def setUp(self):
        self.case=tempfile.TemporaryDirectory(dir=self.out);self.addCleanup(self.case.cleanup);self.root=Path(self.case.name);self.files=self.root/'files';self.files.mkdir();(self.files/'note.txt').write_bytes(b'native');self.manifest=self.root/'manifest.json';self.sha=bundle.freeze(self.files,self.manifest,library=True)
    def run_build(self,values):
        env={key:value for key,value in os.environ.items() if not key.startswith('ALUMINOS_DERP_') and key!='CARGO_FEATURE_TEST_BROWSER_SHELL'};env.update({'OUT_DIR':str(self.root),'CARGO_MANIFEST_DIR':str(ROOT/'kernel')});env.update(values);return subprocess.run([str(self.binary)],env=env,capture_output=True,text=True)
    def inputs(self):return {'ALUMINOS_DERP_LIBRARY':str(self.files),'ALUMINOS_DERP_LIBRARY_MANIFEST':str(self.manifest),'ALUMINOS_DERP_LIBRARY_SHA256':self.sha,'ALUMINOS_DERP_ASSETS':'explicit-frontend','CARGO_FEATURE_TEST_BROWSER_SHELL':'1'}
    def test_absent_library_keeps_empty_table(self):
        result=self.run_build({});self.assertEqual(result.returncode,0,result.stderr);self.assertIn('FILES:&[(&str,&[u8])]=&[]',(self.root/'derp-library.rs').read_text())
    def test_each_partial_input_and_missing_composition_reject(self):
        for key in self.inputs():
            with self.subTest(missing=key):
                values=self.inputs();del values[key];result=self.run_build(values);self.assertNotEqual(result.returncode,0,result.stdout+result.stderr);self.assertFalse((self.root/'derp-library.rs').exists())
    def test_actual_build_function_authenticates_before_table(self):
        values=self.inputs();values['ALUMINOS_DERP_LIBRARY_SHA256']='0'*64;result=self.run_build(values);self.assertNotEqual(result.returncode,0);self.assertIn('manifest hash mismatch',result.stderr);self.assertFalse((self.root/'derp-library.rs').exists());result=self.run_build(self.inputs());self.assertEqual(result.returncode,0,result.stderr);self.assertIn('/note.txt',(self.root/'derp-library.rs').read_text())
if __name__=='__main__':unittest.main()
