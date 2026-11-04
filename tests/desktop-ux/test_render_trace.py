"""Execute the production raster loop and verify direct compositor publication."""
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
    def test_ready_frame_reaches_compositor_without_owner_callback(self):
        source=(ROOT/'toolchains/cxx/arm-browser/presentation-handoff/RenderingThread.cpp').read_text()
        patched=render_trace.patch(source)
        loop=patched[patched.index('    void compositor_loop()\n'):patched.index('\nprivate:')]
        fixture=(ROOT/'toolchains/cxx/arm-browser/presentation-handoff/fixtures/compositor.cpp').read_text()
        fixture=fixture.replace('using i32 = int32_t;', '''#include <ctime>
using i32 = int32_t;
using u64 = uint64_t;
static u64 frame_revision=77;
static u64 latest_model_revision=1;
static u64 native_frame=7;
extern "C" u64 aluminos_shell_frame_v1_capture(u64, uint32_t, uint32_t) { return 42; }
extern "C" void aluminos_shell_frame_v1_retain(u64 value) { assert(!value || value==42); }
extern "C" void aluminos_shell_frame_v1_release(u64 value) { assert(!value || value==42); }
extern "C" u64 aluminos_shell_frame_v1_enter(u64 value) { auto old=native_frame; native_frame=value; return old; }
#include "FrameCapture.h"
u64 aluminos_ux_trace_v1_enter_frame(u64 value) { auto old=frame_revision; frame_revision=value; return old; }
static std::function<void(u64,u64,uintptr_t)> on_native;
void aluminos_compositor_v1_surface(u64 capture,u64 revision,uintptr_t address) { on_native(capture,revision,address); }''')
        fixture=fixture.replace('int scroll_state_snapshot; };','int scroll_state_snapshot; u64 model_revision=2; NativeFrameCapture native_frame=NativeFrameCapture::capture(); };')
        fixture=fixture.replace('    Threading::Mutex m_mutex;', '    u64 m_model_revision=1;\n    NativeFrameCapture m_native_frame=NativeFrameCapture::capture();\n    Threading::Mutex m_mutex;')
        fixture=fixture.replace('aluminos_surface_v1_begin(', 'aluminos_surface_v1_try_begin(')
        fixture=fixture.replace('renderer.m_presentation_callback = [&](Gfx::IntRect viewport, i32 id) {', '''renderer.m_presentation_callback = [](Gfx::IntRect, i32) { assert(false && "JS queue must not gate publication"); };
        on_native = [&](u64 capture, u64 revision, uintptr_t address) {
            assert(capture==42 && address && finishes==writes);
            assert(revision==(multiple_replacements ? 2u : 1u));
            auto viewport=renderer.m_pending_viewport_rect;
            auto id=renderer.m_backing_stores.front_bitmap_id;
            renderer.m_exit=true;''')
        fixture=fixture.replace('        renderer.compositor_loop();', '        latest_model_revision=99; renderer.compositor_loop();')
        fixture=fixture.replace('assert(renderer.m_queued_rasterization_tasks == 1);', 'assert(renderer.m_queued_rasterization_tasks == 0);')
        parent=ROOT/'target/render-trace-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        (output/'AK').mkdir();(output/'AK/Types.h').write_text('#include <cstdint>\nusing u64=uint64_t; using u32=uint32_t;\n')
        for name,body,success in [('production',loop,True),('late-watermark',loop.replace('aluminos_compositor_v1_surface(m_native_frame.id(), m_model_revision,', 'aluminos_compositor_v1_surface(m_native_frame.id(), latest_model_revision,'),False)]:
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
extern "C" u32 aluminos_gpu_v1_enabled(u64 view) { return view==19; }
extern "C" u64 aluminos_shell_frame_v1_capture(u64 view,u32 width,u32 height) {
    assert((view==19 && width==120 && height==64) || (view==23 && width==80 && height==96));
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
        NativeFrameCapture second;
        { NativeRecordingScope resized(23,80,96); second=NativeFrameCapture::capture(); }
        assert(first.coordinates().view==19 && first.coordinates().width==120 && first.coordinates().height==64);
        assert(second.coordinates().view==23 && second.coordinates().width==80 && second.coordinates().height==96);
        auto queued=first;
        auto moved=std::move(queued);
        assert(!queued.id() && readers[first.id()]==2);
        assert(moved.coordinates().view==19 && moved.coordinates().width==120);
        assert(first.gpu_enabled() && moved.gpu_enabled() && !second.gpu_enabled());
        {
            NativeFrameScope outer(first);
            { NativeFrameScope inner(second);assert(active==second.id()); }
            assert(active==first.id());
        }
        assert(!active);
        moved=second; // Cancellation/replacement releases the old queued frame.
        assert(readers[first.id()]==1 && readers[second.id()]==2);
        assert(moved.coordinates().view==23 && moved.coordinates().height==96);
        assert(!moved.gpu_enabled());
        second=second; // Self-assignment must preserve exactly one reader.
        assert(readers[second.id()]==2);
    }
    assert(readers.empty());
    assert(native_recording_coordinates.view==0);
}
'''
        (output/'main.cpp').write_text(source)
        with (output/'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-DALUMINOS_GPU_SURFACES=1','-Wall','-Wextra','-Werror',
                            '-I'+str(output),'-I'+str(ROOT/'personality/browser-shell'),
                            str(output/'main.cpp'),'-o',str(output/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        with (output/'run.log').open('w') as log:
            subprocess.run([str(output/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)

if __name__=='__main__':unittest.main()
