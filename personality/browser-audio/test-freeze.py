#!/usr/bin/env python3
"""Pinned platform-object transfer checks, with retained deterministic inputs."""
import hashlib,importlib.util,time,unittest
from pathlib import Path
root=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('audio_freeze',root/'freeze.py');module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
output=root.parents[1]/'target/audio-freeze-tests'/str(time.time_ns());output.mkdir(parents=True)
def elf(machine=183):
    data=bytearray(64);data[:6]=b'\x7fELF\x02\x01';data[16:18]=(1).to_bytes(2,'little');data[18:20]=machine.to_bytes(2,'little');return data
class FreezeTests(unittest.TestCase):
 def test_explicit_x86_object_and_cross_architecture_rejection(self):
  for name,machine,target,accepted in [('x86-ok',62,'x86_64',True),('arm-as-x86',183,'x86_64',False),('x86-as-arm',62,'aarch64',False)]:
   source=output/f'{name}.o';source.write_bytes(elf(machine));dest=output/f'{name}-frozen.o'
   selection=f'{source}@{hashlib.sha256(source.read_bytes()).hexdigest()}'
   if accepted:
    module.freeze(selection,dest,target);self.assertEqual(dest.read_bytes(),source.read_bytes())
   else:
    with self.assertRaises(ValueError):module.freeze(selection,dest,target)
    self.assertFalse(dest.exists())
 def test_exact_pinned_arm_object_copies(self):
  source=output/'arm.o';source.write_bytes(elf());dest=output/'frozen.o'
  module.freeze(f'{source}@{hashlib.sha256(source.read_bytes()).hexdigest()}',dest)
  self.assertEqual(source.read_bytes(),dest.read_bytes());self.assertEqual(dest.stat().st_mode&0o222,0)
 def test_wrong_hash_and_architecture_create_no_output(self):
  for name,data,digest in [('bad-hash',elf(),'0'*64),('x86',elf(62),None)]:
   source=output/f'{name}.o';source.write_bytes(data);dest=output/f'{name}-output.o'
   with self.assertRaises(ValueError):module.freeze(f'{source}@{digest or hashlib.sha256(data).hexdigest()}',dest)
   self.assertFalse(dest.exists())
 def test_no_symlink_or_selection_fallback(self):
  source=output/'real.o';source.write_bytes(elf());link=output/'link.o';link.symlink_to(source)
  for selection in ['no-selection',f'{link}@{hashlib.sha256(source.read_bytes()).hexdigest()}']:
   with self.assertRaises(ValueError):module.freeze(selection,output/'unused.o')
   self.assertFalse((output/'unused.o').exists())
if __name__=='__main__':unittest.main()
