import unittest
from check_dispatch import REQUIRED, verify


class DispatchLink(unittest.TestCase):
    def test_only_defined_function_is_an_implementation(self):
        verify(' 1: ffffffff80001000 123 FUNC LOCAL DEFAULT 1 entry', {'entry'})
        for line in (' 1: 0000000000000000 0 NOTYPE WEAK DEFAULT UND entry',
                     ' 1: 0000000000000000 0 FUNC WEAK DEFAULT UND entry',
                     ' 1: ffffffff80001000 8 OBJECT GLOBAL DEFAULT 1 entry',
                     ' 1: 0000000000000000 0 FUNC GLOBAL DEFAULT 1 entry', ''):
            with self.subTest(line=line), self.assertRaises(ValueError):
                verify(line, {'entry'})

    def test_browser_image_requires_both_driver_dispatch_tables(self):
        # Supply valid definitions for the other entry points, as in a kernel
        # which retained one archive and left the other lazily linked.
        for entry in ('anv_CreateSampler', 'gfx125_CreateQueryPool', 'nvk_CreateDevice'):
            rows = [f'1: 1000 32 FUNC GLOBAL DEFAULT 1 {name}'
                    for name in REQUIRED if name != entry]
            rows.append(f'2: 0 0 FUNC WEAK DEFAULT UND {entry}')
            with self.subTest(entry=entry), self.assertRaisesRegex(ValueError, entry):
                verify('\n'.join(rows))
