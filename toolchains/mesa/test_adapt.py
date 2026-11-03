import unittest
from check_rust import adapt


class Adapt(unittest.TestCase):
    def test_preserves_notice_docs_and_rejects_unhandled_services(self):
        header = '// Copyright Example\n// SPDX-License-Identifier: MIT\n'
        original = header + '//! Module contract\nuse std::ops::Range;\n'
        output = adapt(original)
        self.assertIn(header, output)
        self.assertIn('use core::ops::Range;', output)
        self.assertLess(output.index('//! Module contract'), output.index('use alloc::'))
        for service in ['thread', 'fs', 'sync', 'io']:
            with self.assertRaises(ValueError):
                adapt(header + f'use std::{service};\n')
        with self.assertRaises(ValueError):
            adapt('// SPDX-License-Identifier: GPL-2.0\nuse std::ops;\n')


if __name__ == '__main__':
    unittest.main()
