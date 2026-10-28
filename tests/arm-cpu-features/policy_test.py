#!/usr/bin/env python3
"""Focused frozen-artifact feature contract checks; execute on a Spark."""
import importlib.util,pathlib,socket,unittest
assert socket.gethostname().startswith('spark')
root=pathlib.Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('trial',root/'toolchains/cxx/arm-browser/derivative15/recipe/trial-inputs.py');trial=importlib.util.module_from_spec(spec);spec.loader.exec_module(trial)
class PolicyTest(unittest.TestCase):
 def test_legacy_and_explicit_baseline(self):
  self.assertEqual(trial.cpu_policy({'schema':1},{}),'armv8-a')
  self.assertEqual(trial.cpu_policy({'schema':2,'arm_isa':'armv8-a'},{'arm_isa':'armv8-a'}),'armv8-a')
 def test_explicit_feature(self):
  self.assertEqual(trial.cpu_policy({'schema':2,'arm_isa':'armv8-a+lse'},{'arm_isa':'armv8-a+lse'}),'armv8-a+lse')
 def test_feature_cannot_lose_requirement_or_override_policy(self):
  for descriptor,policy in [({'schema':1},{'arm_isa':'armv8-a+lse'}),({'schema':1,'arm_isa':'armv8-a+lse'},{}),({'schema':2},{}),({'schema':2,'arm_isa':'armv8-a+lse'},{}),({'schema':2,'arm_isa':'armv8-a'},{'arm_isa':'armv8-a+lse'}),({'schema':2,'arm_isa':'native'},{'arm_isa':'native'}),({'schema':True},{}),({'schema':3},{})]:
   with self.subTest(descriptor=descriptor,policy=policy),self.assertRaises(ValueError):trial.cpu_policy(descriptor,policy)
if __name__=='__main__':unittest.main()
