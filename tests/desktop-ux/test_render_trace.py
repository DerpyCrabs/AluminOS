"""Execute the patched production compositor with a delayed owner callback."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'personality/browser-shell'))
import render_trace

class RenderRevision(unittest.TestCase):
    def test_queued_frame_keeps_its_model_revision_and_restores_owner_context(self):
        source=(ROOT/'toolchains/cxx/arm-browser/presentation-handoff/RenderingThread.cpp').read_text()
        patched=render_trace.patch(source)
        loop=patched[patched.index('    void compositor_loop()\n'):patched.index('\nprivate:')]
        fixture=(ROOT/'toolchains/cxx/arm-browser/presentation-handoff/fixtures/compositor.cpp').read_text()
        fixture=fixture.replace('using i32 = int32_t;', '''using i32 = int32_t;
using u64 = uint64_t;
static u64 frame_revision=77;
static u64 latest_model_revision=1;
u64 aluminos_ux_trace_v1_enter_frame(u64 value) { auto old=frame_revision; frame_revision=value; return old; }''')
        fixture=fixture.replace('int scroll_state_snapshot; };','int scroll_state_snapshot; u64 model_revision=2; };')
        fixture=fixture.replace('    Threading::Mutex m_mutex;', '    u64 m_model_revision=1;\n    Threading::Mutex m_mutex;')
        fixture=fixture.replace('callback(); m_exit = true;', 'latest_model_revision=99; callback(); assert(frame_revision==77); m_exit = true;')
        fixture=fixture.replace('assert(++callbacks == 1', 'assert(frame_revision==(multiple_replacements ? 2u : 1u));\n            assert(++callbacks == 1')
        parent=ROOT/'target/render-trace-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        for name,body,success in [('production',loop,True),('late-watermark',loop.replace('enter_frame(model_revision)','enter_frame(latest_model_revision)'),False)]:
            run=output/name;run.mkdir();(run/'loop.inc').write_text(body);(run/'main.cpp').write_text(fixture)
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O0','-Wall','-Wextra','-Werror',str(run/'main.cpp'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            with (run/'run.log').open('w') as log:
                result=subprocess.run([str(run/'test')],cwd=run,stdout=log,stderr=subprocess.STDOUT)
            self.assertEqual(result.returncode==0,success)
        print('Renderer interleaving artifacts:',output)

if __name__=='__main__':unittest.main()
