#!/usr/bin/env python3
"""Runner allocation changes must not relax pinned bundle validation."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
root=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('trial',root/'toolchains/cxx/arm-browser/derivative15/recipe/trial-inputs.py')
trial=importlib.util.module_from_spec(spec);spec.loader.exec_module(trial)
class RunnerTests(unittest.TestCase):
 def test_allocated_hosts_reach_exact_selection_validation(self):
  for host in ('spark-a862','spark-acb5','spark-a862.example','spark-acb5.example'):
   with self.subTest(host=host), patch.object(trial.socket,'gethostname',return_value=host):
    with self.assertRaisesRegex(ValueError,'selection must be id@sha256'):
     trial.freeze(Path('/unused-output'),'invalid')
 def test_other_hosts_fail_before_output_or_store_access(self):
  for host in ('localhost','spark-a862-pretend','spark-acb5-pretend',''):
   with self.subTest(host=host), tempfile.TemporaryDirectory() as tmp, patch.object(trial.socket,'gethostname',return_value=host):
    output=Path(tmp)/'output'
    with self.assertRaisesRegex(ValueError,'allocated Spark only'):
     trial.freeze(output,'invalid')
    self.assertFalse(output.exists())
 def test_spark1_requires_explicit_allocated_store(self):
  with patch.dict(trial.os.environ,{},clear=True):
   with self.assertRaisesRegex(ValueError,'Spark1 requires explicit trial store'):
    trial.allocated_store('spark-13c3')
 def test_explicit_store_is_real_absolute_and_has_no_fallback(self):
  with tempfile.TemporaryDirectory() as tmp:
   store=Path(tmp)/'allocated';store.mkdir()
   with patch.dict(trial.os.environ,{'ALUMINOS_ARM_TRIAL_STORE':str(store)}):
    self.assertEqual(trial.allocated_store('spark-13c3'),store)
   link=Path(tmp)/'link';link.symlink_to(store,target_is_directory=True)
   for bad in ('relative',str(Path(tmp)/'absent'),str(link)):
    with patch.dict(trial.os.environ,{'ALUMINOS_ARM_TRIAL_STORE':bad}):
     with self.assertRaises(ValueError):trial.allocated_store('spark-13c3')
if __name__=='__main__':unittest.main()
