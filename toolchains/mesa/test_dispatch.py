import unittest
from check_dispatch import verify


class DispatchLink(unittest.TestCase):
    def test_only_defined_function_is_an_implementation(self):
        verify(' 1: ffffffff80001000 123 FUNC LOCAL DEFAULT 1 entry', {'entry'})
        for line in (' 1: 0000000000000000 0 NOTYPE WEAK DEFAULT UND entry',
                     ' 1: 0000000000000000 0 FUNC WEAK DEFAULT UND entry',
                     ' 1: ffffffff80001000 8 OBJECT GLOBAL DEFAULT 1 entry',
                     ' 1: 0000000000000000 0 FUNC GLOBAL DEFAULT 1 entry', ''):
            with self.subTest(line=line), self.assertRaises(ValueError):
                verify(line, {'entry'})
