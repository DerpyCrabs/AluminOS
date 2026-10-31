#!/usr/bin/env python3
import sys
sys.dont_write_bytecode = True
import unittest
from prepare import validate_target

class Target(unittest.TestCase):
    def test_closed_target_and_kernel_abi(self):
        arm=['--target=aarch64-unknown-aluminos','-march=armv8-a','-ffreestanding']
        x86=['--target=x86_64-unknown-aluminos','-mno-red-zone','-mcmodel=kernel','-march=x86-64','-ffreestanding']
        validate_target(arm,'aarch64'); validate_target(x86,'x86_64')
        for flags,target in [(arm,'x86_64'),(x86,'aarch64'),(x86+arm,'x86_64'),(x86[:-1],'x86_64'),(x86[1:],'x86_64'),(x86+['-DSK_GANESH'],'x86_64')]:
            with self.subTest(flags=flags), self.assertRaises(AssertionError): validate_target(flags,target)

if __name__=='__main__': unittest.main()
