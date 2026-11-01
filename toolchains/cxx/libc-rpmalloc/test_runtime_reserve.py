import copy
import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest

HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('runtime_reserve',HERE/'compose-runtime-reserve.py')
package=importlib.util.module_from_spec(spec);spec.loader.exec_module(package)


def row(name,body):return dict(name=name,body=body,sha256=hashlib.sha256(body).hexdigest())
def member(name,body):
    header=name.encode().ljust(16)+b'0'.ljust(12)+b'0'.ljust(6)+b'0'.ljust(6)+b'100644'.ljust(8)+str(len(body)).encode().ljust(10)+b'`\n'
    return header+body+(b'\n' if len(body)&1 else b'')


class RuntimeReserve(unittest.TestCase):
    def fixture(self):
        before=[row('Same.cpp.o',b'first'),row('rpmalloc-rpmalloc.o',b'eager'),
                row('Same.cpp.o',b'last'),row('rpmalloc-native.o',b'backing')]
        after=copy.deepcopy(before)
        for i in [1,3]:after[i]=row(before[i]['name'],b'reserve'+bytes([i]))
        proof=dict(parent_descriptor_sha256=package.BASELINE,changed_members=sorted(package.MEMBERS),
                   parent_member_sha256={r['name']:r['sha256'] for r in before if r['name'] in package.MEMBERS},
                   new_member_sha256={r['name']:r['sha256'] for r in after if r['name'] in package.MEMBERS})
        return before,after,proof

    def test_only_two_occurrences_change_with_duplicate_neighbors_preserved(self):
        before,after,proof=self.fixture()
        self.assertEqual(set(package.reserve_delta(before,after,proof)),{1,3})
        after[2]=row('Same.cpp.o',b'unreviewed')
        with self.assertRaises(ValueError):package.reserve_delta(before,after,proof)

    def test_reordered_missing_or_ambiguous_allocator_member_rejected(self):
        before,after,proof=self.fixture()
        for changed in [after[:-1],list(reversed(after)),after+[after[1]]]:
            with self.assertRaises(ValueError):package.reserve_delta(before,changed,proof)
        before.append(before[1]);after.append(after[1])
        with self.assertRaises(ValueError):package.reserve_delta(before,after,proof)

    def test_wrong_baseline_hash_or_donor_member_proof_rejected(self):
        before,after,proof=self.fixture()
        for change in [lambda p:p.update(parent_descriptor_sha256='bad'),
                       lambda p:p['changed_members'].pop(),
                       lambda p:p['parent_member_sha256'].update({'rpmalloc-native.o':'bad'}),
                       lambda p:p['new_member_sha256'].update({'rpmalloc-native.o':'bad'})]:
            changed=copy.deepcopy(proof);change(changed)
            with self.assertRaises(ValueError):package.reserve_delta(before,after,changed)

    def test_unrelated_runtime_leaf_inventory_or_payload_delta_rejected(self):
        before=[row('libc.a',b'eager'),row('liblagom-js.a',b'initialized'),row('liblagom-gc.a',b'original')]
        after=copy.deepcopy(before);after[0]=row('libc.a',b'reserve')
        package.runtime_delta(before,after,{'libc.a'})
        for altered in [after[::-1],after[:-1],after+[row('extra.a',b'bad')]]:
            with self.assertRaises(ValueError):package.runtime_delta(before,altered,{'libc.a'})
        after[2]=row('liblagom-gc.a',b'diagnostic')
        with self.assertRaises(ValueError):package.runtime_delta(before,after,{'libc.a'})

    def test_real_archive_replacement_keeps_all_other_payloads_and_order(self):
        before,after,proof=self.fixture();names=b'rpmalloc-rpmalloc.o/\nrpmalloc-native.o/\n'
        data=b'!<arch>\n'+member('/',b'old-index')+member('//',names)
        for r in before:
            name='/0' if r['name']=='rpmalloc-rpmalloc.o' else '/'+str(len(b'rpmalloc-rpmalloc.o/\n')) if r['name']=='rpmalloc-native.o' else r['name']+'/'
            data+=member(name,r['body'])
        with tempfile.TemporaryDirectory() as temporary:
            path=Path(temporary)/'libc.a';path.write_bytes(data)
            parsed=package.context.context.members(path)
            replacements=package.reserve_delta(parsed,after,proof)
            path.write_bytes(package.context.replace_payloads(data,replacements))
            updated=package.context.context.members(path)
            package.context.validate_delta(parsed,updated,replacements)
            self.assertEqual([r['body'] for r in updated],[r['body'] for r in after])
            self.assertNotIn(b'old-index',path.read_bytes())


if __name__=='__main__':unittest.main()
