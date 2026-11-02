"""Execute the production SDK rewrite with eligible and retiring windows."""
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'personality/browser-shell'))
import background_media
class RenderQueue(unittest.TestCase):
    def test_one_loop_owned_task(self):
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        fixture=Path(__file__).parent/'fixtures/render-queue'
        upstream=(fixture/'upstream.inc').read_text()
        rewritten=background_media.patch(upstream+background_media.OLD)
        production=rewritten[:rewritten.index(background_media.NEW)]
        owned=production.replace('queue_a_task(Task::Source::Rendering, this, nullptr, *m_rendering_task_function);','queue_global_task(Task::Source::Rendering, *navigable->active_window(), *m_rendering_task_function);')
        parent=ROOT/'target/render-queue-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        for name,source,passes in [('production',production,True),('per-window',upstream,False),('window-owned',owned,False)]:
            run=output/name;run.mkdir();(run/'queue.inc').write_text(source)
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror','-I'+str(run),str(fixture/'driver.cpp'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            result=subprocess.run([str(run/'test')],capture_output=True)
            (run/'result.txt').write_bytes(result.stdout+result.stderr)
            self.assertEqual(result.returncode==0,passes,name)
        print('Render queue evidence:',output)
if __name__=='__main__':unittest.main()
