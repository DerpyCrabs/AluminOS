"""Closed architecture dispatch; actual runtime authentication stays in kvm_modes."""
import importlib.util
from pathlib import Path
import sys
import tempfile
import subprocess
import time
import types
import unittest
from unittest.mock import patch

ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'scripts'))
spec=importlib.util.spec_from_file_location('workspace_launch',ROOT/'scripts/test-shell-workspace.py')
helper=importlib.util.module_from_spec(spec);spec.loader.exec_module(helper)

class Launch(unittest.TestCase):
    def test_x86_requires_explicit_bundle_and_preserves_verifier_result(self):
        with tempfile.TemporaryDirectory() as directory:
            path=Path(directory);sentinel=(['authenticated-command'],{'authenticated':'environment'})
            with self.assertRaisesRegex(ValueError,'authenticated mind bundle'):helper.prepare_launch(path,path,'x86_64',None)
            with patch.object(helper,'load',return_value=types.SimpleNamespace(prepare_workspace=lambda *args:sentinel)) as load:
                with self.assertRaisesRegex(ValueError,'explicit x86'):helper.prepare_launch(path,path,'aarch64',path)
                load.assert_not_called()
                self.assertIs(helper.prepare_launch(path,path,'x86_64',path),sentinel)
                load.assert_called_once()

    def test_arm_still_requires_fresh_single_clock_and_copies_https(self):
        with tempfile.TemporaryDirectory() as directory:
            path=Path(directory);boot=path/'boot';out=path/'out';boot.mkdir();out.mkdir();(boot/'https').mkdir();(boot/'https/proof').write_text('arm')
            clock=boot/'clock-prelaunch.txt';now=int(time.time())
            for value in (now-300,now+10):
                clock.write_text(f'window-start={value}\n')
                with self.assertRaisesRegex(ValueError,'fresh authenticated'):helper.prepare_launch(boot,out,'aarch64',None)
            clock.write_text(f'window-start={now}\nwindow-start={now}\n')
            with self.assertRaisesRegex(ValueError,'fresh authenticated'):helper.prepare_launch(boot,out,'aarch64',None)
            clock.write_text(f'window-start={now}\n')
            self.assertEqual(helper.prepare_launch(boot,out,'aarch64',None),(None,None))
            self.assertEqual((out/'https/proof').read_text(),'arm')

    def test_diagnostic_architecture_and_cycle_guards_precede_launch(self):
        for flags,expected in ((['--x86-stack-preflight'],'x86 stack preflight requires explicit mind bundle'),
            (['--target','x86_64','--mind-kvm-bundle','unused','--fatal-build13-gdb'],'build13 diagnostic addresses require ARM'),
            (['--cycles','21'],'choose zero to20')):
            result=subprocess.run([sys.executable,'-B',str(ROOT/'scripts/test-shell-workspace.py'),'unused','unused-output',*flags],capture_output=True,text=True)
            self.assertNotEqual(result.returncode,0);self.assertIn(expected,result.stderr)

if __name__=='__main__':unittest.main()
