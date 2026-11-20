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
        for name in ('libAluminOSCurrentBrowserEntry.a','libAluminOSCurrentGPU.a','libSDL3.a',*m.RUNTIME):
            p=self.root/name;p.write_bytes(name.encode())
            self.records.append(dict(name=name,source=str(p),sha256=m.sha(p)))
        self.manifest=self.root/'runtime.json'
        self.proof=self.root/'bulk.json'
        digest=m.sha(self.root/'libc.a')
        self.proof.write_text(json.dumps(dict(schema=2,integration='SDK source preparation; all libc consumers',archive_sha256=digest)))
        self.resources=self.root/'resources.tar';self.resources.write_bytes(b'authenticated browser resources')
        self.manifest.write_text(json.dumps(dict(schema=1,kind='aluminos-current-js-x86_64',entry='browser',presentation='gpu',inputs=self.records,
            resources=dict(source=str(self.resources),sha256=m.sha(self.resources)),
            bulk_read_proof=dict(source=str(self.proof),sha256=m.sha(self.proof),archive_sha256=digest))))
        self.game=self.root/'game.a';self.game.write_bytes(b'game')
        (self.root/'camera.a').write_bytes(b'camera')
        self.sdl=self.root/'sdl.a';self.sdl.write_bytes(b'sdl')
        (self.root/'PAK0.PAK').write_bytes(b'private assets excluded')

    def package(self):
        return m.package(self.manifest,m.sha(self.manifest),self.game,self.sdl,self.root/'output',self.root/'camera.a',dict(revision='test'))

    def test_system_keeps_browser_and_game_with_one_runtime(self):
        manifest=self.package();data=json.loads(manifest.read_text())
        expected=['libAluminOSCamera.a','libAluminOSVkQuake.a',*[r['name'] for r in self.records]]
        self.assertEqual([r['name'] for r in data['inputs']],expected)
        self.assertEqual(data['applications'],['ladybird','vkquake','camera'])
        self.assertEqual(data['entry'],'browser')
        self.assertEqual(sum(r['name']=='libSDL3.a' for r in data['inputs']),1)
        self.assertEqual((manifest.parent/'libSDL3.a').read_bytes(),b'sdl')
        self.assertFalse((manifest.parent/'PAK0.PAK').exists())
        self.game.write_bytes(b'rebuilt');self.resources.unlink();self.proof.unlink()
        m.freeze_module.validate(manifest,m.sha(manifest))
        m.freeze_module.freeze(manifest,m.sha(manifest),self.root/'frozen')
        self.assertEqual((self.root/'frozen/current-engine-entry.txt').read_text(),'browser\n')
        self.assertEqual((self.root/'frozen/resources.tar').read_bytes(),b'authenticated browser resources')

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

    def test_packaging_cannot_replace_a_complete_system_with_game_only(self):
        data=json.loads(self.manifest.read_text());data['entry']='probe'
        self.manifest.write_text(json.dumps(data))
        with self.assertRaises(ValueError):
            self.package()
        self.assertFalse((self.root/'output').exists())

    def test_system_closure_rejects_missing_application_or_resources(self):
        manifest=self.package();data=json.loads(manifest.read_text())
        for changed in [dict(data,resources={}),dict(data,inputs=data['inputs'][1:]),dict(data,applications=['vkquake'])]:
            bad=self.root/'bad.json';bad.write_text(json.dumps(changed))
            with self.assertRaises((ValueError,KeyError)):m.freeze_module.validate(bad,m.sha(bad))



if __name__=='__main__':unittest.main()
