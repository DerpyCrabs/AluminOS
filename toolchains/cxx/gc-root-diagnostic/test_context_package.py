"""Duplicate archive names require authenticated occurrence replacement."""
import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('context_package', HERE/'package_context.py')
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def member(name, body):
    header = name.encode().ljust(16)+b'0'.ljust(12)+b'0'.ljust(6)+b'0'.ljust(6)+b'100644'.ljust(8)+str(len(body)).encode().ljust(10)+b'`\n'
    return header+body+(b'\n' if len(body)&1 else b'')


class ArchiveOccurrences(unittest.TestCase):
    def test_exact_middle_occurrence_changes_and_neighbors_order_survive(self):
        data = b'!<arch>\n'+member('/', b'old-symbol-index')+member('Same.cpp.o/', b'first')+member('Same.cpp.o/', b'middle')+member('Same.cpp.o/', b'last')
        replacements = {1:(hashlib.sha256(b'middle').hexdigest(), b'replacement-with-different-size')}
        with tempfile.TemporaryDirectory() as temporary:
            before, after = Path(temporary)/'before.a', Path(temporary)/'after.a'
            before.write_bytes(data)
            after.write_bytes(package.replace_payloads(data, replacements))
            original, updated = package.context.members(before), package.context.members(after)
            package.validate_delta(original, updated, replacements)
            self.assertEqual([row['body'] for row in updated], [b'first', replacements[1][1], b'last'])
            self.assertNotIn(b'old-symbol-index', after.read_bytes())
            with self.assertRaises(ValueError): package.validate_delta(original, list(reversed(updated)), replacements)
            with self.assertRaises(ValueError): package.validate_delta(original, updated[:2], replacements)

    def test_missing_or_changed_predecessor_cannot_select_another_same_name(self):
        data = b'!<arch>\n'+member('Same.cpp.o/', b'first')+member('Same.cpp.o/', b'second')
        for replacements in ({2:(hashlib.sha256(b'second').hexdigest(), b'new')},
                             {0:(hashlib.sha256(b'second').hexdigest(), b'new')}):
            with self.assertRaises(ValueError): package.replace_payloads(data, replacements)

    def test_long_names_and_unrelated_payload_changes_are_checked(self):
        data = b'!<arch>\n'+member('//', b'LongSource.cpp.o/\n')+member('/0', b'first')+member('/0', b'second')
        replacements = {1:(hashlib.sha256(b'second').hexdigest(), b'new')}
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary)/'archive.a'
            path.write_bytes(data); before = package.context.members(path)
            path.write_bytes(package.replace_payloads(data, replacements)); after = package.context.members(path)
            package.validate_delta(before, after, replacements)
            self.assertEqual([row['name'] for row in after], ['LongSource.cpp.o']*2)
            after[0]['sha256'] = 'changed'
            with self.assertRaises(ValueError): package.validate_delta(before, after, replacements)


if __name__ == '__main__': unittest.main()
