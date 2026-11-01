"""Execute the shared rendering clock through close/reopen and reentrant input."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]

class RenderPulse(unittest.TestCase):
    def test_one_render_opportunity_with_reentrant_window_retirement(self):
        text=(ROOT/'personality/browser-shell/ShellView.cpp').read_text()
        body=text[text.index('class RenderPulse {'):text.index('static RenderPulse s_render_pulse;')]
        parent=ROOT/'target/render-pulse-tests';parent.mkdir(parents=True,exist_ok=True)
        run=Path(tempfile.mkdtemp(dir=parent))
        (run/'pulse.inc').write_text(body)
        (run/'driver.cpp').write_bytes((ROOT/'tests/desktop-ux/fixtures/render-pulse/driver.cpp').read_bytes())
        with (run/'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror',str(run/'driver.cpp'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(run/'test')],check=True)

if __name__=='__main__':unittest.main()
