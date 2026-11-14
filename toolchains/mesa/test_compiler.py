import unittest
from check_compiler import adapt_compiler


class CompilerAdapt(unittest.TestCase):

    def test_unhandled_service_is_rejected(self):
        notice = '// Copyright Example\n// SPDX-License-Identifier: MIT\n'
        with self.assertRaises(ValueError):
            adapt_compiler(notice + 'use std::fs;\n')


if __name__ == '__main__':
    unittest.main()
