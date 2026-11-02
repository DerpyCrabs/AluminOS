"""Execute the production mixer rewrite across EOF, starvation and real silence."""
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'personality/browser-shell'))
import audio_mixer
class AudioMixer(unittest.TestCase):
    def test_available_source_extent_preserves_mixing_and_timestamps(self):
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        fixture=Path(__file__).parent/'fixtures/audio-mixer'
        upstream=(fixture/'upstream.inc').read_text()
        parent=ROOT/'target/audio-mixer-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        for name,source,passes in [('production',audio_mixer.patch(upstream),True),('unbounded-silence',upstream,False)]:
            run=output/name;run.mkdir();(run/'mixer.inc').write_text(source)
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror','-I'+str(run),str(fixture/'driver.cpp'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            result=subprocess.run([str(run/'test')],capture_output=True)
            (run/'result.txt').write_bytes(result.stdout+result.stderr)
            self.assertEqual(result.returncode==0,passes,name)
        print('Mixer extent evidence:',output)
if __name__=='__main__':unittest.main()
