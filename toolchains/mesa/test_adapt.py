import unittest
from check_rust import adapt


class Adapt(unittest.TestCase):
    def test_rejects_unhandled_services_and_non_mit_source(self):
        header = '// Copyright Example\n// SPDX-License-Identifier: MIT\n'
        for service in ['thread', 'fs', 'sync', 'io']:
            with self.assertRaises(ValueError):
                adapt(header + f'use std::{service};\n')
        with self.assertRaises(ValueError):
            adapt('// SPDX-License-Identifier: GPL-2.0\nuse std::ops;\n')


if __name__ == '__main__':
    unittest.main()
