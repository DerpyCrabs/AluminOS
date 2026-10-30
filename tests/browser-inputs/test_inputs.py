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

    def test_historical_source_selection_is_explicit_exact_and_truthful(self):
        current=self.root/'shared.cpp';current.write_text('new shared implementation')
        snapshot=self.root/'fixtures'/'frozen.cpp';snapshot.parent.mkdir();snapshot.write_text('preserved archive source')
        sha=hashlib.sha256(snapshot.read_bytes()).hexdigest()
        sources={'shared.cpp':sha}
        selection={'shared.cpp':{'path':'fixtures/frozen.cpp','sha256':sha}}
        self.assertEqual(module.verify_sources(self.root,sources,selection),{'fixtures/frozen.cpp':sha})
        for invalid in [{}, {'shared.cpp':dict(selection['shared.cpp'],sha256='0'*64)},
                        {'shared.cpp':dict(selection['shared.cpp'],path='../escape')},
                        {'other.cpp':selection['shared.cpp']}]:
            with self.assertRaises(ValueError):module.verify_sources(self.root,sources,invalid)
        snapshot.write_text('mutated historical source')
        with self.assertRaises(ValueError):module.verify_sources(self.root,sources,selection)

    def test_compatibility_derivative_changes_only_the_authenticated_entry(self):
        source=self.root/'compatibility.h';source.write_text('global browser identity')
        pin=hashlib.sha256(source.read_bytes()).hexdigest()
        records=[dict(name=name,source='/base/'+name,recorded_source='/base/'+name,sha256='1'*64)
                 for name in ['libaluminos-browser-entry.a','liblagom-web.a','liblagom-webview.a']]
        layer=dict(path='build/compatibility/entry.a',base_sha256='1'*64,sha256='2'*64,
                   sources={'compatibility.h':pin})
        changed,provenance=module.apply_compatibility(records,self.root,layer,self.root)
        self.assertEqual(changed[1:],records[1:])
        self.assertEqual(records[0]['sha256'],'1'*64)
        self.assertEqual(changed[0]['sha256'],'2'*64)
        self.assertEqual(provenance,{'compatibility.h':pin})
        for bad in [dict(layer,path='../escape'),dict(layer,base_sha256='0'*64),
                    dict(layer,sources={'compatibility.h':'0'*64})]:
            with self.assertRaises(ValueError):module.apply_compatibility(records,self.root,bad,self.root)

    def test_actual_x86_entry_fixture_matches_the_original_archive_source_pin(self):
        root=Path(sys.argv[0]).resolve().parents[2]
        layer=root/'toolchains/cxx/browser-interaction'
        original=json.loads((layer/'render.lock.json').read_text())['sources']
        selection=json.loads((layer/'x86-sources.lock.json').read_text())
        provenance=module.verify_sources(root,original,selection)
        record=selection['personality/libc/browser-entry/entry.cpp']
        self.assertEqual(provenance[record['path']],original['personality/libc/browser-entry/entry.cpp'])
        self.assertNotIn('personality/libc/browser-entry/entry.cpp',provenance)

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
