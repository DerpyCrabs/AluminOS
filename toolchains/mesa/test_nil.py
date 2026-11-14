import unittest
from target_nil import adapt_nil


class NilAdaptation(unittest.TestCase):


    def test_unknown_runtime_and_non_mit_source_fail_closed(self):
        for text in ('use std::mem;', '// SPDX-License-Identifier: GPL-2.0\n',
                     '// SPDX-License-Identifier: MIT\nuse std::thread;'):
            with self.assertRaises(ValueError):
                adapt_nil(text)
