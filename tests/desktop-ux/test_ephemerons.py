"""Execute the production conditional-edge worklist, including a leaking negative control."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'personality/browser-shell'))
import ephemerons

class Ephemerons(unittest.TestCase):
    def test_cycles_dead_keys_late_keys_and_transitive_worklist(self):
        parent=ROOT/'target/ephemeron-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        for name,source,passes in [('production',ephemerons.CONTEXT,True),
            ('unconditional-values',ephemerons.CONTEXT.replace('if (!s_ephemeron_edges || &s_ephemeron_edges->visitor != &visitor || key.is_marked())','if (true)'),False)]:
            run=output/name;run.mkdir()
            (run/'production-ephemerons.inc').write_text(source)
            binary=run/'test'
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror','-I'+str(run),str(ROOT/'tests/desktop-ux/fixtures/gc/ephemerons.cpp'),'-o',str(binary)],stdout=log,stderr=subprocess.STDOUT,check=True)
            with (run/'run.log').open('w') as log:
                result=subprocess.run([str(binary)],cwd=run,stdout=log,stderr=subprocess.STDOUT)
            self.assertEqual(result.returncode==0,passes)
        print('Ephemeron worklist evidence:',output)

if __name__=='__main__':unittest.main()
