#!/usr/bin/env python3
"""Closed guest ISA and pinned public frontend header selection regressions."""
import sys
sys.dont_write_bytecode=True
import json
from pathlib import Path
import shlex
import tempfile
import unittest
from compile_inputs import load,target,stage_headers,authenticate,X86_HEADERS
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
 def test_load_preserves_exact_flags_and_rejects_ambiguous_entry(self):
  directory=self.directory();db=directory/'compile_commands.json'
  flags=['/compiler with space/clang++','--target=x86_64-unknown-aluminos','-mno-red-zone','-mcmodel=kernel','-march=x86-64','--sysroot=/pinned root/sysroots/x86_64','-o','old.o','-c','/sdk/AluminOSBrowser/NativeView.cpp']
  entry={'file':flags[-1],'directory':'/pinned root/build/x86_64-browser','command':shlex.join(flags)};db.write_text(json.dumps([entry]))
  actual,loaded,arch=load(db,'x86_64');self.assertEqual(actual,entry);self.assertEqual(loaded,flags);self.assertEqual(arch,'x86_64')
  db.write_text(json.dumps([entry,entry]))
  with self.assertRaises(ValueError):load(db)
 def test_pinned_derivative_headers_and_drift_rejection(self):
  directory=self.directory();include,records=stage_headers(ROOT,directory,'x86_64')
  self.assertEqual(set(records),set(X86_HEADERS))
  for relative,(name,_) in X86_HEADERS.items():self.assertEqual((include/name).read_bytes(),(ROOT/relative).read_bytes())
  self.assertEqual(stage_headers(ROOT,directory,'aarch64'),(None,{}))
  changed=self.directory()
  for relative in X86_HEADERS:
   path=changed/relative;path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes((ROOT/relative).read_bytes())
  path=changed/'personality/libc/browser/NativeView.h';path.write_bytes(path.read_bytes()+b'\n// drift\n')
  with self.assertRaises(ValueError):stage_headers(changed,directory/'wrong','x86_64')
 def test_changed_compiler_is_rejected_before_execution(self):
  compiler=self.directory()/'host/usr/lib/llvm-19/bin/clang++';compiler.parent.mkdir(parents=True);compiler.write_bytes(b'wrong compiler')
  (compiler.parents[2]/'aarch64-linux-gnu').mkdir()
  with self.assertRaises(ValueError):authenticate([str(compiler)])

if __name__=='__main__':unittest.main()
