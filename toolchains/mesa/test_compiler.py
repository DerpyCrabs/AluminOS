import unittest
from check_compiler import adapt_compiler


class CompilerAdapt(unittest.TestCase):
    def test_portable_array_and_union_find_imports(self):
        result = adapt_compiler('// SPDX-License-Identifier: MIT\n'
            'use std::collections::{hash_map, HashMap};\n'
            'fn indices() -> [usize; 4] { std::array::from_fn(|i| i) }\n')
        self.assertIn('use hashbrown::{hash_map, HashMap};', result)
        self.assertIn('core::array::from_fn(|i| i)', result)
        self.assertNotIn('std::', result)

    def test_preserves_notices_and_error_propagation(self):
        notice = '// Copyright Example\n// SPDX-License-Identifier: MIT\n'
        result = adapt_compiler(notice + 'use std::io;\n'
            'fn error() -> io::Error { io::Error::last_os_error() }\n')
        self.assertTrue(result.endswith('fn error() -> io::Error { io::Error::last_os_error() }\n'))
        self.assertIn(notice, result)
        self.assertIn('use crate::io;', result)
        with self.assertRaises(ValueError):
            adapt_compiler(notice + 'use std::fs;\n')


if __name__ == '__main__':
    unittest.main()
