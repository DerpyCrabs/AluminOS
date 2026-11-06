"""Exercise production cache-maintenance scheduling against a deterministic clock."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]


def function(source, signature):
    start = source.index(signature)
    end = source.index('{', start) + 1
    depth = 1
    while depth:
        depth += (source[end] == '{') - (source[end] == '}')
        end += 1
    return source[start:end]


class Maintenance(unittest.TestCase):
    def test_render_activity_defers_age_cleanup_but_idle_reclaims(self):
        source = (ROOT / 'toolchains/cxx/current/gpu/NativeSkiaBackend.cpp').read_text()
        methods = '\n'.join(function(source, name) for name in (
            'void NativeSkiaBackend::perform_post_flush_cleanup()',
            'void NativeSkiaBackend::note_render_activity()'))
        fixture = r'''
#include <cassert>
#include <functional>
#include <memory>
#include <vector>
static long now=0; static int cleaned=0;
namespace AK {struct Duration {long value;static Duration from_seconds(long n){return {n*1000};}};}
namespace Core {
struct Timer {
    long interval,due=-1;std::function<void()> callback;
    static inline std::vector<std::weak_ptr<Timer>> timers;
    static std::shared_ptr<Timer> create_single_shot(AK::Duration d,std::function<void()> f) {
        auto t=std::make_shared<Timer>();t->interval=d.value;t->callback=f;timers.push_back(t);return t;
    }
    void restart(){due=now+interval;}
};
}
void advance(long time) {
    now=time;
    for(auto& weak:Core::Timer::timers) if(auto t=weak.lock();t&&t->due>=0&&t->due<=now) {
        t->due=-1;t->callback();
    }
}
namespace Gfx {struct SkiaBackendContext {void perform_post_flush_cleanup(){++cleaned;}};}
struct NativeSkiaBackend:Gfx::SkiaBackendContext {
    std::shared_ptr<Core::Timer> m_idle_cleanup;
    void assert_owner()const{}
    void perform_post_flush_cleanup();
    void note_render_activity();
};
METHODS
int main() {
    {
        NativeSkiaBackend backend;
        // Several seconds of raster work must not synchronously destroy caches.
        for(long t=0;t<=10000;t+=8){advance(t);backend.perform_post_flush_cleanup();assert(cleaned==0);}
        // Native scene motion counts as activity even when Skia itself is idle.
        for(long t=10008;t<=20000;t+=8){advance(t);backend.note_render_activity();assert(cleaned==0);}
        advance(24999);assert(cleaned==0);
        advance(25000);assert(cleaned==1);
        advance(35000);assert(cleaned==1); // No repeating idle wakeup.
        backend.perform_post_flush_cleanup();
    }
    advance(40000);assert(cleaned==1); // Timer cannot outlive its backend.
}
'''.replace('METHODS', methods)
        with tempfile.TemporaryDirectory(prefix='aluminos-gpu-maintenance-') as directory:
            path = Path(directory)
            (path / 'test.cpp').write_text(fixture)
            subprocess.run(['c++', '-std=c++20', '-Wall', '-Wextra', '-Werror', str(path / 'test.cpp'), '-o', str(path / 'test')], check=True)
            subprocess.run([str(path / 'test')], check=True)


if __name__ == '__main__':
    unittest.main()
