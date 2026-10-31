#!/usr/bin/env python3
import sys
sys.dont_write_bytecode=True
import unittest
from x86_candidate import validate_rows
class Manifest(unittest.TestCase):
    def test_only_gfx_may_change_and_order_and_kind_are_exact(self):
        base=[dict(name='liblagom-gfx.a',kind='archive',sha256='old'),dict(name='decoder.a',kind='archive',sha256='same')]
        valid=[dict(base[0],sha256='new'),base[1]]
        validate_rows(base,valid)
        for rows in [base,valid[::-1],valid+[valid[0]],[valid[0],dict(base[1],sha256='new')],[dict(valid[0],kind='object'),base[1]]]:
            with self.subTest(rows=rows),self.assertRaises(AssertionError):validate_rows(base,rows)
if __name__=='__main__':unittest.main()
