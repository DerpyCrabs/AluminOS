"""Execute the production GPU admission and backing-store branches."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'personality/browser-shell'))
import render_trace
import gpu_backing

class GpuDispatch(unittest.TestCase):
    def test_backpressure_retains_latest_viewport_without_cpu_backing(self):
        source=(ROOT/'toolchains/cxx/arm-browser/presentation-handoff/RenderingThread.cpp').read_text()
        patched=render_trace.patch(source,gpu=True)
        start=patched.index('                if (m_cached_display_list && m_native_frame.gpu_enabled())')
        end=patched.index('                if (m_cached_display_list && m_backing_stores.is_valid())',start)
        branch=patched[start:end]
        fixture=r'''
#include <cassert>
#include <optional>
#include <ctime>
struct Rect {int width,height;};
namespace Threading {struct Mutex {};struct MutexLocker {MutexLocker(Mutex&) {}};}
namespace Painting {struct ScrollStateSnapshotByDisplayList {int value;explicit ScrollStateSnapshotByDisplayList(int v):value(v){}};}
struct Capture {bool gpu_enabled() const {return true;}};
static int attempts=0;
bool native_gpu_submit(Capture,unsigned revision,int list,Painting::ScrollStateSnapshotByDisplayList scroll) {
    assert(revision==42 && list==17 && scroll.value==9);
    return ++attempts!=1;
}
struct Renderer {
    std::optional<int> m_cached_display_list=17;
    Capture m_native_frame;
    unsigned m_model_revision=42;
    int m_cached_scroll_state_snapshot=9;
    Threading::Mutex m_mutex;
    bool m_needs_present=false;
    Rect m_pending_viewport_rect {800,600};
    void run() {
        Rect viewport_rect {640,480};
        for (int step=0;step<2;++step) {
#include "branch.inc"
            assert(false && "GPU admission must not fall through to CPU raster");
        }
    }
};
int main() {
    Renderer initial;initial.run();
    assert(attempts==2 && initial.m_needs_present && initial.m_pending_viewport_rect.width==640);
    attempts=0;Renderer newer;newer.m_needs_present=true;newer.run();
    assert(attempts==2 && newer.m_pending_viewport_rect.width==800);
}
'''
        parent=ROOT/'target/gpu-dispatch-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        (output/'branch.inc').write_text(branch);(output/'main.cpp').write_text(fixture)
        with (output/'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror',str(output/'main.cpp'),'-o',str(output/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(output/'test')],check=True)

    def test_gpu_backing_uses_no_cpu_allocation_or_callback(self):
        parent=ROOT/'target/gpu-dispatch-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='backing-',dir=parent))
        (output/'AK').mkdir();(output/'AK/Types.h').write_text('#include <cstdint>\nusing u32=uint32_t;using u64=uint64_t;\n')
        fixture=r"""
#include <cassert>
#include <AK/Types.h>
namespace Gfx {struct IntSize {int width,height;};}
static int cpu_allocations=0,cpu_callbacks=0;
struct Client {u64 value=19;u64 id() {return value;}};
struct Page {Client c;Client& client() {return c;}};
struct Navigable {Page p;Page& page() {return p;}};
struct BackingStoreManager {
    Navigable* m_navigable;
    Gfx::IntSize m_allocated_size {};
    void reallocate_backing_stores(Gfx::IntSize);
};
extern "C" u32 aluminos_gpu_v1_enabled(u64 view) {return view==19;}
#include "backing.inc"
int main() {
    Navigable navigable;BackingStoreManager manager {&navigable};
    manager.reallocate_backing_stores({640,480});
    manager.reallocate_backing_stores({800,600});
    assert(cpu_allocations==0 && cpu_callbacks==0);
    assert(manager.m_allocated_size.width==800 && manager.m_allocated_size.height==600);
    navigable.p.c.value=20;
    manager.reallocate_backing_stores({320,240});
    assert(cpu_allocations==1 && cpu_callbacks==1 && manager.m_allocated_size.width==320);
}
"""
        original=gpu_backing.ANCHOR+'\n    ++cpu_allocations;++cpu_callbacks;m_allocated_size=size;\n}\n'
        (output/'backing.inc').write_text(gpu_backing.patch(original));(output/'main.cpp').write_text(fixture)
        with (output/'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror','-I'+str(output),str(output/'main.cpp'),'-o',str(output/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(output/'test')],check=True)

    def test_backing_patch_fails_closed_on_changed_sdk(self):
        with self.assertRaises(ValueError):gpu_backing.patch('different allocator')
        with self.assertRaises(ValueError):gpu_backing.patch(gpu_backing.ANCHOR*2)

if __name__=='__main__':unittest.main()
