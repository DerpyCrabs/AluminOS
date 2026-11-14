#!/usr/bin/env python3
"""Guest ISA and current SDK input regressions."""
import sys
sys.dont_write_bytecode=True
from pathlib import Path
import tempfile
import unittest
from compile_inputs import target,authenticate
ROOT=Path(__file__).resolve().parents[2]

class Inputs(unittest.TestCase):
 def directory(self):
  base=ROOT/'target/shell-compile-input-tests';base.mkdir(parents=True,exist_ok=True)
  return Path(tempfile.mkdtemp(dir=base))
 def test_guest_target_and_kernel_abi_are_closed(self):
  arm=['--target=aarch64-unknown-aluminos'];x86=['--target=x86_64-unknown-aluminos','-mno-red-zone','-mcmodel=kernel','-march=x86-64']
  self.assertEqual(target(arm,'aarch64'),'aarch64');self.assertEqual(target(x86,'x86_64'),'x86_64')
  for flags,expected in [(arm,'x86_64'),(x86,'aarch64'),(x86[1:],None),(arm+x86,None),(['--target=x86_64-linux-gnu'],None),(x86[:-1],None)]:
   with self.subTest(flags=flags):
    with self.assertRaises(ValueError):target(flags,expected)
 def test_current_sdk_compiler_and_optional_libraries(self):
  import platform
  sdk=self.directory();compiler=sdk/'host/usr/lib/llvm-19/bin/clang++';compiler.parent.mkdir(parents=True);compiler.write_bytes(b'compiler fixture')
  self.assertEqual(authenticate([str(compiler)]),(compiler,None))
  libraries=sdk/'host/usr/lib'/f'{platform.machine()}-linux-gnu';libraries.mkdir()
  self.assertEqual(authenticate([str(compiler)]),(compiler,libraries))
  real=compiler.with_name('clang');compiler.rename(real);compiler.symlink_to('clang')
  self.assertEqual(authenticate([str(compiler)]),(compiler,libraries))
 def test_missing_compiler_is_rejected(self):
  compiler=self.directory()/'host/usr/lib/llvm-19/bin/clang++'
  with self.assertRaises(ValueError):authenticate([str(compiler)])

if __name__=='__main__':unittest.main()
