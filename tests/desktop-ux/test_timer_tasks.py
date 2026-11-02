"""Production timer edges retain live inputs, never inactive scalar storage."""
from pathlib import Path
import os
import resource
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
class TimerTasks(unittest.TestCase):
    def test_precise_timer_payload_with_poisoned_inactive_optional(self):
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        actual=(ROOT/'personality/browser-shell/TimerTaskState.inc').read_text()
        parent=ROOT/'target/timer-state-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        variants=[('production',actual,True),
            ('conservative-storage',actual.replace('visitor.visit(arguments);','visitor.visit(arguments); visitor.visit(reinterpret_cast<GC::Cell*>(previous_id.payload));'),False),
            ('missing-arguments',actual.replace('visitor.visit(arguments);',''),False),
            ('missing-script',actual.replace('visitor.visit(initiating_script);',''),False)]
        for name,source,passes in variants:
            run=output/name;run.mkdir();(run/'state.inc').write_text(source)
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror','-I'+str(run),str(Path(__file__).parent/'fixtures/timers/state.cpp'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            result=subprocess.run([str(run/'test')],capture_output=True)
            (run/'result.txt').write_bytes(result.stdout+result.stderr)
            self.assertEqual(result.returncode==0,passes,name)
        print('Precise timer evidence:',output)
if __name__=='__main__':unittest.main()
