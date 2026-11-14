import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec=importlib.util.spec_from_file_location('quake_package',Path(__file__).with_name('package.py'))
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)


class GamePackage(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory();self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)
        self.records=[]
        for name in (*m.RUNTIME,'libAluminOSCurrentBrowserEntry.a'):
            p=self.root/name;p.write_bytes(name.encode())
            self.records.append(dict(name=name,source=str(p),sha256=m.sha(p)))
        self.manifest=self.root/'runtime.json'
        self.proof=self.root/'bulk.json'
        digest=m.sha(self.root/'libc.a')
        self.proof.write_text(json.dumps(dict(schema=1,member='options_ansi_generic_file-io.cpp.o',archive_sha256=digest)))
        self.manifest.write_text(json.dumps(dict(schema=1,kind='aluminos-current-js-x86_64',inputs=self.records,
            bulk_read_proof=dict(source=str(self.proof),sha256=m.sha(self.proof),archive_sha256=digest))))
        self.game=self.root/'game.a';self.game.write_bytes(b'game')
        self.sdl=self.root/'sdl.a';self.sdl.write_bytes(b'sdl')
        (self.root/'PAK0.PAK').write_bytes(b'private assets excluded')

    def package(self):
        return m.package(self.manifest,m.sha(self.manifest),self.game,self.sdl,self.root/'output',dict(revision='test'))

    def test_exact_native_closure_and_frozen_copies(self):
        manifest=self.package();data=json.loads(manifest.read_text())
        expected=['libAluminOSVkQuake.a','libSDL3.a',*m.RUNTIME]
        self.assertEqual([r['name'] for r in data['inputs']],expected)
        self.assertEqual(set(p.name for p in manifest.parent.iterdir()),set(expected)|{'manifest.json'})
        self.game.write_bytes(b'rebuilt')
        m.freeze_module.validate(manifest,m.sha(manifest))
        m.freeze_module.freeze(manifest,m.sha(manifest),self.root/'frozen')
        self.assertEqual((self.root/'frozen/current-engine-entry.txt').read_text(),'vkquake\n')

    def test_donor_tampering_rejected_before_output(self):
        (self.root/'libc.a').write_bytes(b'wrong runtime')
        with self.assertRaisesRegex(ValueError,'digest mismatch'):self.package()
        self.assertFalse((self.root/'output').exists())

    def test_bulk_proof_must_bind_the_actual_runtime(self):
        original=json.loads(self.manifest.read_text())
        for change in ('missing','tampered','mismatched'):
            data=json.loads(json.dumps(original))
            if change=='missing':del data['bulk_read_proof']
            elif change=='tampered':data['bulk_read_proof']['sha256']='0'*64
            else:data['bulk_read_proof']['archive_sha256']='0'*64
            self.manifest.write_text(json.dumps(data))
            with self.assertRaisesRegex(ValueError,'bulk fread'):
                m.runtime_inputs(self.manifest,m.sha(self.manifest))
        self.manifest.write_text(json.dumps(original))
        self.assertEqual(len(m.runtime_inputs(self.manifest,m.sha(self.manifest))),len(m.RUNTIME))

    def test_runtime_preflight_rejects_game_as_donor(self):
        manifest=self.package()
        with self.assertRaisesRegex(ValueError,'current runtime donor'):
            m.runtime_inputs(manifest,m.sha(manifest))
        self.assertEqual(len(m.runtime_inputs(self.manifest,m.sha(self.manifest))),len(m.RUNTIME))

    def test_game_closure_rejects_missing_sdl_or_browser_resources(self):
        manifest=self.package();data=json.loads(manifest.read_text())
        for changed in [dict(data,resources={}),dict(data,inputs=data['inputs'][1:])]:
            bad=self.root/'bad.json';bad.write_text(json.dumps(changed))
            with self.assertRaises(ValueError):m.freeze_module.validate(bad,m.sha(bad))


if __name__=='__main__':unittest.main()
