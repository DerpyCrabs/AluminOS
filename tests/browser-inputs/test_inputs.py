import hashlib
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('browser_inputs', sys.argv.pop(1))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class Inputs(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.records = []
        for name, kind in [('entry.a', 'archive'), ('lib.a', 'archive'),
                           ('allocator-bridge.o', 'object'), ('resources.tar', 'resources')]:
            source = self.root / name
            source.write_bytes(name.encode())
            self.records.append(dict(name=name, kind=kind, source=str(source),
                                     recorded_source=str(source), sha256=hashlib.sha256(source.read_bytes()).hexdigest()))

    def test_derivative_requires_complete_set_and_exact_base(self):
        names=['libaluminos-browser-entry.a','liblagom-web.a','liblagom-webview.a']
        records=[dict(name=n,kind='archive',source='/old/'+n,recorded_source='/old/'+n,sha256=str(i)*64) for i,n in enumerate(names)]
        replacements=[dict(name=n,path='build/new/'+n,base_sha256=str(i)*64,sha256='a'*64) for i,n in enumerate(names)]
        result=module.apply_derivative(records,self.root,replacements)
        self.assertEqual([r['name'] for r in result],names)
        self.assertTrue(all(r['sha256']=='a'*64 for r in result))
        self.assertEqual(result[1]['base_sha256'],'1'*64)
        self.assertEqual(records[1]['sha256'],'1'*64)
        for changed in [replacements[:2],replacements+[replacements[0]],
                        [dict(replacements[0],base_sha256='f'*64),*replacements[1:]],
                        [dict(replacements[0],path='../escape'),*replacements[1:]]]:
            with self.assertRaises(ValueError):module.apply_derivative(records,self.root,changed)

    def test_freezes_order_bytes_and_provenance(self):
        out = self.root / 'out'
        module.freeze_files(out, self.records, {'pin.json': 'abc'})
        self.assertEqual((out / 'link-inputs.txt').read_text(), 'entry.a\nlib.a\nallocator-bridge.o\n')
        manifest = json.loads((out / 'inputs-manifest.json').read_text())
        self.assertEqual(len(manifest), 4)
        for record in manifest:
            data = out / record['name']
            self.assertEqual(hashlib.sha256(data.read_bytes()).hexdigest(), record['sha256'])
            self.assertEqual(data.stat().st_mode & 0o222, 0)
        self.assertEqual(json.loads((out / 'provenance.json').read_text())['evidence_sha256'], {'pin.json': 'abc'})
        with self.assertRaises(ValueError):
            module.freeze_files(out, self.records, {})

    def test_rejects_changed_missing_and_colliding_inputs(self):
        for mutation in ['hash', 'missing', 'collision', 'escape']:
            records = [dict(r) for r in self.records]
            if mutation == 'hash': records[0]['sha256'] = '0' * 64
            if mutation == 'missing': records[0]['source'] += '.absent'
            if mutation == 'collision': records[1]['name'] = records[0]['name']
            if mutation == 'escape': records[0]['name'] = '../escape.a'
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                module.freeze_files(self.root / mutation, records, {})


unittest.main()
