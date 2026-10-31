#!/usr/bin/env python3
"""Architecture selection preserves target flags and rejects crossed DBs."""
import importlib.util,unittest
from pathlib import Path
root=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('audio_compile',root/'compile.py');module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
class CompileTests(unittest.TestCase):
 def test_native_flags_and_owned_source_survive_each_target(self):
  for target,old in [('aarch64','/home/crab/Projects/AluminOS-closure15-normal01/work'),('x86_64','/home/crab/Projects/AluminOS-cxx-entry')]:
   row={'command':f'clang++ --target={target}-unknown-aluminos --sysroot={old}/sysroots/{target} -mno-red-zone -mcmodel=kernel -O2 -c old.cpp -o old.o'}
   cmd=module.build_command(row,Path('/target/cache'),root,Path('/target/native.o'),target)
   self.assertIn(f'--target={target}-unknown-aluminos',cmd)
   self.assertIn(f'--sysroot=/target/cache/work/sysroots/{target}',cmd)
   self.assertIn('-mcmodel=kernel',cmd);self.assertIn('-mno-red-zone',cmd)
   self.assertEqual(cmd[cmd.index('-c')+1],str(root/'PlaybackStream.cpp'))
   self.assertNotIn('-DALUMINOS_AUDIO_DIAGNOSTIC_CONTROLS=1',cmd)
   other='x86_64' if target=='aarch64' else 'aarch64'
   with self.assertRaises(ValueError):module.build_command(row,Path('/target/cache'),root,Path('/target/native.o'),other)
 def test_duplicate_or_unknown_target_is_not_guessed(self):
  for command in ['clang++ -c a -o b','clang++ --target=x86_64-unknown-aluminos --target=aarch64-unknown-aluminos -c a -o b']:
   with self.assertRaises(ValueError):module.build_command({'command':command},Path('/target/cache'),root,Path('/target/out.o'),'x86_64')
if __name__=='__main__':unittest.main()
