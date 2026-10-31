"""Archive preservation controls; run on a remote architecture runner."""
import importlib.util
from pathlib import Path
import unittest
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('handoff_package', HERE / 'package.py')
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class MemberPreservation(unittest.TestCase):
    def setUp(self):
        self.before = [dict(name=name, sha256='old-' + name) for name in
                       ('Document.cpp.o', 'Other.cpp.o', 'RenderingThread.cpp.o')]
        self.expected = {name: 'new-' + name for name in ('Document.cpp.o', 'RenderingThread.cpp.o')}
        self.after = [dict(row, sha256=self.expected.get(row['name'], row['sha256'])) for row in self.before]

    def test_exact_two_member_delta(self):
        package.validate_members(self.before, self.after, self.expected)

    def test_unrelated_change_rejected(self):
        self.after[1]['sha256'] = 'changed'
        with self.assertRaisesRegex(ValueError, 'unrelated'):
            package.validate_members(self.before, self.after, self.expected)

    def test_missing_wrong_and_duplicate_member_rejected(self):
        for after in (self.before, list(reversed(self.after)), self.after[:-1]):
            with self.subTest(after=after), self.assertRaises(ValueError):
                package.validate_members(self.before, after, self.expected)
        self.after[0]['sha256'] = 'wrong-document'
        with self.assertRaisesRegex(ValueError, 'hash'):
            package.validate_members(self.before, self.after, self.expected)
        with self.assertRaisesRegex(ValueError, 'one occurrence'):
            package.validate_members(self.before + [self.before[0]], self.after + [self.after[0]], self.expected)


if __name__ == '__main__':
    unittest.main()
