import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('freeze', Path(__file__).with_name('freeze.py'))
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)


class ClosureTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.records = []
        for name in ('engine.a', 'allocator-bridge.o'):
            p = self.root/name; p.write_bytes(name.encode())
            self.records.append(dict(name=name,source=str(p),sha256=m.sha(p)))
        self.manifest = self.root/'manifest.json'

    def write(self):
        self.manifest.write_text(json.dumps(dict(schema=1,kind='aluminos-current-js-x86_64',inputs=self.records)))
        return m.sha(self.manifest)

    def test_authenticated_inputs(self):
        self.assertEqual(m.validate(self.manifest, self.write())['inputs'], self.records)

    def test_manifest_tampering(self):
        digest = self.write()
        self.manifest.write_text(self.manifest.read_text()+' ')
        with self.assertRaisesRegex(ValueError, 'manifest digest'):m.validate(self.manifest,digest)

    def test_archive_tampering(self):
        digest = self.write()
        (self.root/'engine.a').write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError, 'input digest'):m.validate(self.manifest,digest)

    def test_bad_names(self):
        for name in ('../engine.a', 'engine.o', 'allocator-bridge.o', 'dir\\engine.a'):
            with self.subTest(name=name):
                self.records[0]['name'] = name
                with self.assertRaises(ValueError):m.validate(self.manifest,self.write())

    def test_bridge_required(self):
        self.records[-1]['name'] = 'other.o'
        with self.assertRaises(ValueError):m.validate(self.manifest,self.write())

    def test_resource_closure(self):
        self.write()
        resource = self.root/'resources.tar'; resource.write_bytes(b'resources')
        data = json.loads(self.manifest.read_text())
        data['resources'] = dict(source=str(resource), sha256=m.sha(resource))
        self.manifest.write_text(json.dumps(data))
        expected = m.sha(self.manifest)
        frozen = self.root/'frozen'
        m.freeze(self.manifest, expected, frozen)
        self.assertEqual((frozen/'browser-resources.tar').read_bytes(), b'resources')
        frozen.chmod(0o755)
        resource.write_bytes(b'tampered')
        with self.assertRaisesRegex(ValueError, 'resources digest'):
            m.validate(self.manifest, expected)

    def test_resource_free_manifest_removes_prior_bundle(self):
        output = self.root/'frozen'; output.mkdir()
        (output/'browser-resources.tar').write_bytes(b'old resources')
        m.freeze(self.manifest, self.write(), output)
        self.assertFalse((output/'browser-resources.tar').exists())
        output.chmod(0o755)

    def test_browser_entry_binds_both_kernel_and_boot_resource_names(self):
        self.write()
        data=json.loads(self.manifest.read_text())
        data['entry']='browser'
        data['inputs'][0]['name']='libAluminOSCurrentBrowserEntry.a'
        self.manifest.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError,'archive and resources'):
            m.validate(self.manifest,m.sha(self.manifest))
        resource=self.root/'resources.tar';resource.write_bytes(b'current resources')
        data['resources']=dict(source=str(resource),sha256=m.sha(resource))
        self.manifest.write_text(json.dumps(data))
        output=self.root/'frozen'
        m.freeze(self.manifest,m.sha(self.manifest),output)
        self.assertEqual((output/'current-engine-entry.txt').read_text(),'browser\n')
        for name in ['resources.tar','browser-resources.tar']:
            self.assertEqual((output/name).read_bytes(),resource.read_bytes())
        output.chmod(0o755)
        m.freeze(self.manifest,self.write(),output)
        self.assertFalse((output/'resources.tar').exists())
        self.assertEqual((output/'current-engine-entry.txt').read_text(),'probe\n')
        output.chmod(0o755)

    def test_unknown_entry_is_rejected(self):
        self.write();data=json.loads(self.manifest.read_text());data['entry']='other'
        self.manifest.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError,'unsupported current engine entry'):
            m.validate(self.manifest,m.sha(self.manifest))


if __name__ == '__main__':unittest.main()
