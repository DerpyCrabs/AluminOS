import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('close_inputs', HERE / 'inputs.py')
inputs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(inputs)


class FrozenInputs(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(dir=HERE.parents[2] / 'target')
        self.root = Path(self.tmp.name)
        self.candidate = self.root / 'candidate'
        self.candidate.mkdir()
        (self.candidate / 'evidence').mkdir()
        names = [(f'lib{i}.a', 'archive') for i in range(76)]
        names += [('allocator-bridge.o', 'object'), ('resources.tar', 'resources')]
        rows = []
        for name, kind in names:
            path = self.candidate / name
            path.write_bytes(name.encode())
            rows.append(dict(name=name, kind=kind, sha256=inputs.sha(path)))
        self.value = dict(id='browser-close-x86-01', architecture='x86_64',
            parent_sha256='0008671792d128dc250a78d40fa38cbbcc079b364f1abb71937c41ec095a5ae4',
            inputs=rows, evidence={})

    def tearDown(self):
        self.tmp.cleanup()

    def seal(self):
        path = self.candidate / 'descriptor.json'
        path.write_text(json.dumps(self.value))
        return inputs.sha(path)

    def test_exact_closure_is_copied_and_read_only(self):
        output = self.root / 'frozen'
        inputs.freeze(self.candidate, self.seal(), output)
        for row in self.value['inputs']:
            self.assertEqual(inputs.sha(output / row['name']), row['sha256'])
            self.assertFalse((output / row['name']).stat().st_mode & 0o222)
        self.assertEqual(len((output / 'link-inputs.txt').read_text().splitlines()), 77)

    def test_wrong_hash_and_modified_payload_reject(self):
        expected = self.seal()
        with self.assertRaises(ValueError):
            inputs.freeze(self.candidate, '0' * 64, self.root / 'bad-hash')
        (self.candidate / 'lib0.a').write_bytes(b'changed')
        with self.assertRaises(ValueError):
            inputs.freeze(self.candidate, expected, self.root / 'bad-payload')

    def test_image_request_child_requires_browser_close_predecessor(self):
        self.value['id'] = 'image-ownership-x86-01'
        with self.assertRaises(ValueError):
            inputs.freeze(self.candidate, self.seal(), self.root / 'wrong-parent')
        self.value['parent_sha256'] = 'f106cbafdcef5a5d8952de74ce62d39978ccd96c7dd92efb8606c15ba959dfde'
        inputs.freeze(self.candidate, self.seal(), self.root / 'image-child')

    def test_wrong_architecture_and_duplicate_member_reject(self):
        self.value['architecture'] = 'aarch64'
        with self.assertRaises(ValueError):
            inputs.freeze(self.candidate, self.seal(), self.root / 'bad-arch')
        self.value['architecture'] = 'x86_64'
        self.value['inputs'][1] = self.value['inputs'][0]
        with self.assertRaises(ValueError):
            inputs.freeze(self.candidate, self.seal(), self.root / 'duplicate')

    def test_symlink_rejects_even_when_payload_matches(self):
        expected = self.seal()
        path = self.candidate / 'lib0.a'
        path.rename(self.root / 'payload')
        path.symlink_to(self.root / 'payload')
        with self.assertRaises(ValueError):
            inputs.freeze(self.candidate, expected, self.root / 'symlink')


if __name__ == '__main__':
    unittest.main()
