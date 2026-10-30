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
  for host in ('spark-13c3','localhost','spark-a862-pretend','spark-acb5-pretend',''):
   with self.subTest(host=host), tempfile.TemporaryDirectory() as tmp, patch.object(trial.socket,'gethostname',return_value=host):
    output=Path(tmp)/'output'
    with self.assertRaisesRegex(ValueError,'Spark2/3 only'):
     trial.freeze(output,'invalid')
    self.assertFalse(output.exists())
if __name__=='__main__':unittest.main()
