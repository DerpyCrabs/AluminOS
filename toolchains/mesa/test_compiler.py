import unittest
from check_compiler import adapt_compiler


class CompilerAdapt(unittest.TestCase):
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
