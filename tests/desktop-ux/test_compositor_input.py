"""Execute the current desktop compositor loop and its completion publication."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
ROOT = Path(__file__).resolve().parents[2]

class InputDrain(unittest.TestCase):
    def test_current_loop_drains_and_publishes_stop_without_extra_delay(self):
        source = (ROOT/'toolchains/cxx/current/services/KernelBrowserEntry.cpp').read_text()
        body = source[source.index('void* compositor_main(void*)'):source.index('class Network final')]
        fixture = '''#include <cassert>
#include <atomic>
#include <cstdint>
namespace AK::MemoryOrder { constexpr auto memory_order_release = std::memory_order_release; }
struct Root { std::atomic<bool> gpu_finished{false}; } state;
Root* root = &state;
static int ticks=0,enters=0;
void aluminos_compositor_v1_enter() { ++enters; }
uint32_t aluminos_compositor_v1_tick() {
    ++ticks; assert(ticks<=4); assert(!state.gpu_finished.load());
    return ticks==4 ? 2 : ticks%2;
}
[[maybe_unused]] void unexpected_sleep() { assert(false); }
'''+body+'''
int main() {
    assert(compositor_main(nullptr)==nullptr);
    assert(ticks==4 && enters==1);
    assert(state.gpu_finished.load(std::memory_order_acquire));
}
'''
        parent=ROOT/'target/compositor-input-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent,prefix='current-'))
        mutations=[('production',fixture,True),
            ('extra-delay',fixture.replace('!= 2) { }','!= 2) { unexpected_sleep(); }'),False),
            ('ignore-stop',fixture.replace('!= 2)', '!= 99)'),False),
            ('missing-publication',fixture.replace('store(true,','store(false,'),False)]
        for name,text,success in mutations:
            src=out/(name+'.cpp');src.write_text(text);binary=out/name
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror',str(src),'-o',str(binary)],check=True)
            with (out/(name+'.log')).open('w') as log:
                result=subprocess.run([str(binary)],stdout=log,stderr=log,cwd=out)
            self.assertEqual(result.returncode==0,success,name)

if __name__=='__main__':unittest.main()
