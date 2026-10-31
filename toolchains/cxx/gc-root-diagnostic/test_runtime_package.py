"""The uninstrumented composition must retain exact caller occurrences."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('runtime_package', Path(__file__).with_name('package_runtime.py'))
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def member(name, body):
    return dict(name=name, body=body, sha256=hashlib.sha256(body).hexdigest())


class RuntimeComposition(unittest.TestCase):
    def test_descriptor_payload_and_symlink_admission(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root/'object.a').write_bytes(b'actual')
            row = dict(name='object.a', sha256=package.base.sha(root/'object.a'))
            descriptor = dict(archives=[], evidence=[], bridge=row,
                              resources=dict(name='resources.tar', sha256=hashlib.sha256(b'resources').hexdigest()))
            (root/'resources.tar').write_bytes(b'resources')
            (root/'descriptor.json').write_text(json.dumps(descriptor))
            pin = package.base.sha(root/'descriptor.json')
            package.authenticated(root, pin)
            (root/'object.a').write_bytes(b'changed')
            with self.assertRaises(ValueError):
                package.authenticated(root, pin)
            (root/'object.a').write_bytes(b'actual')
            (root/'alias').symlink_to(root/'object.a')
            with self.assertRaises(ValueError):
                package.authenticated(root, pin)

    def fixture(self):
        before = [member('Same.cpp.o', b'untouched')]
        before += [member('Same.cpp.o', str(index).encode()) for index in range(4)]
        after = copy.deepcopy(before)
        objects = []
        for index, (source, sha) in enumerate(package.context.context.SOURCES.items(), 1):
            after[index] = member('Same.cpp.o', b'fixed'+str(index).encode())
            objects.append(dict(source=source, source_sha256=sha, index=index,
                                member='Same.cpp.o', predecessor=before[index]['sha256'], object=after[index]['sha256']))
        return before, after, dict(objects=objects)

    def test_four_occurrences_only_with_same_name_neighbor(self):
        before, after, proof = self.fixture()
        package.caller_delta(before, after, proof)
        after[0] = member('Same.cpp.o', b'unrelated')
        with self.assertRaises(ValueError):
            package.caller_delta(before, after, proof)

    def test_missing_wrong_duplicate_or_uninitialized_caller_rejected(self):
        before, after, proof = self.fixture()
        for mutate in (lambda p:p['objects'].pop(),
                       lambda p:p['objects'][0].update(index=0),
                       lambda p:p['objects'][1].update(index=1),
                       lambda p:p['objects'][0].update(object=before[1]['sha256'])):
            changed = copy.deepcopy(proof)
            mutate(changed)
            with self.assertRaises(ValueError):
                package.caller_delta(before, after, changed)

    def test_missing_or_reordered_inventory_rejected(self):
        before, after, proof = self.fixture()
        with self.assertRaises(ValueError):
            package.caller_delta(before, after[:-1], proof)
        after[0]['name'] = 'unexpected.o'
        with self.assertRaises(ValueError):
            package.caller_delta(before, after, proof)


if __name__ == '__main__':
    unittest.main()
