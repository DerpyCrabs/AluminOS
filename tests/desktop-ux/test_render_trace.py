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
static u64 native_frame=7;
extern "C" u64 aluminos_shell_frame_v1_capture(u64, uint32_t, uint32_t) { return 42; }
extern "C" void aluminos_shell_frame_v1_retain(u64 value) { assert(!value || value==42); }
extern "C" void aluminos_shell_frame_v1_release(u64 value) { assert(!value || value==42); }
extern "C" u64 aluminos_shell_frame_v1_enter(u64 value) { auto old=native_frame; native_frame=value; return old; }
#include "FrameCapture.h"
u64 aluminos_ux_trace_v1_enter_frame(u64 value) { auto old=frame_revision; frame_revision=value; return old; }''')
        fixture=fixture.replace('int scroll_state_snapshot; };','int scroll_state_snapshot; u64 model_revision=2; NativeFrameCapture native_frame=NativeFrameCapture::capture(); };')
        fixture=fixture.replace('    Threading::Mutex m_mutex;', '    u64 m_model_revision=1;\n    NativeFrameCapture m_native_frame=NativeFrameCapture::capture();\n    Threading::Mutex m_mutex;')
        fixture=fixture.replace('callback(); m_exit = true;', 'latest_model_revision=99; callback(); assert(frame_revision==77 && native_frame==7); m_exit = true;')
        fixture=fixture.replace('assert(++callbacks == 1', 'assert(native_frame==42);\n            assert(frame_revision==(multiple_replacements ? 2u : 1u));\n            assert(++callbacks == 1')
        parent=ROOT/'target/render-trace-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        (output/'AK').mkdir();(output/'AK/Types.h').write_text('#include <cstdint>\nusing u64=uint64_t; using u32=uint32_t;\n')
        for name,body,success in [('production',loop,True),('late-watermark',loop.replace('enter_frame(model_revision)','enter_frame(latest_model_revision)'),False)]:
            run=output/name;run.mkdir();(run/'loop.inc').write_text(body);(run/'main.cpp').write_text(fixture)
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O0','-Wall','-Wextra','-Werror','-I'+str(output),'-I'+str(ROOT/'personality/browser-shell'),str(run/'main.cpp'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            with (run/'run.log').open('w') as log:
                result=subprocess.run([str(run/'test')],cwd=run,stdout=log,stderr=subprocess.STDOUT)
            self.assertEqual(result.returncode==0,success)
        print('Renderer interleaving artifacts:',output)

    def test_capture_copy_move_cancellation_and_nested_presentation_release_exactly_once(self):
        parent=ROOT/'target/render-trace-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='ownership-',dir=parent))
        (output/'AK').mkdir();(output/'AK/Types.h').write_text('#include <cstdint>\nusing u64=uint64_t; using u32=uint32_t;\n')
        source=r'''
#include <cassert>
#include <map>
#include <utility>
#include "FrameCapture.h"
static std::map<u64,unsigned> readers;
static u64 next_id=0,active=0;
extern "C" u64 aluminos_shell_frame_v1_capture(u64 view,u32 width,u32 height) {
    assert(view==19 && width==120 && height==64);
    auto id=++next_id;readers[id]=1;return id;
}
extern "C" void aluminos_shell_frame_v1_retain(u64 id) {
    if (id) {assert(readers.contains(id));++readers[id];}
}
extern "C" void aluminos_shell_frame_v1_release(u64 id) {
    if (id) {assert(readers.contains(id));if (!--readers[id]) readers.erase(id);}
}
extern "C" u64 aluminos_shell_frame_v1_enter(u64 id) {
    assert(!id || readers.contains(id));auto old=active;active=id;return old;
}
int main() {
    {
        NativeRecordingScope recording(19,120,64);
        auto first=NativeFrameCapture::capture();
        auto second=NativeFrameCapture::capture();
        auto queued=first;
        auto moved=std::move(queued);
        assert(!queued.id() && readers[first.id()]==2);
        {
            NativeFrameScope outer(first);
            { NativeFrameScope inner(second);assert(active==second.id()); }
            assert(active==first.id());
        }
        assert(!active);
        moved=second; // Cancellation/replacement releases the old queued frame.
        assert(readers[first.id()]==1 && readers[second.id()]==2);
        second=second; // Self-assignment must preserve exactly one reader.
        assert(readers[second.id()]==2);
    }
    assert(readers.empty());
    assert(native_recording_coordinates.view==0);
}
'''
        (output/'main.cpp').write_text(source)
        with (output/'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror',
                            '-I'+str(output),'-I'+str(ROOT/'personality/browser-shell'),
                            str(output/'main.cpp'),'-o',str(output/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        with (output/'run.log').open('w') as log:
            subprocess.run([str(output/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)

if __name__=='__main__':unittest.main()
