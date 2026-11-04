"""Execute the real compositor loop: productive ticks must not take an idle delay."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
class InputDrain(unittest.TestCase):
    def test_progress_drains_and_idle_preserves_interrupted_sleep(self):
        source=(ROOT/'personality/browser-shell/NativeBridge.cpp').read_text()
        body=source[source.index('static void* compositor_main'):source.index('extern "C" uint32_t aluminos_shell_v1_start_desktop')]
        body=body.replace('nanosleep(', 'fake_sleep(')
        fixture='''#include <cassert>
#include <cstdint>
#include <ctime>
static int ticks=0,sleeps=0,enters=0;
void aluminos_compositor_v1_enter() { ++enters; }
uint32_t aluminos_compositor_v1_tick() { ++ticks; assert(ticks<=3); return ticks<3; }
int fake_sleep(timespec* requested,timespec* remaining) {
    ++sleeps; assert(ticks==3);
    if(sleeps==1) { assert(requested->tv_nsec==4000000); remaining->tv_nsec=1000000;return -1; }
    assert(requested->tv_nsec==1000000);throw 7;
}
'''+body+'''
int main() { try { compositor_main(nullptr); } catch(int value) {assert(value==7);}
    assert(ticks==3 && enters==1 && sleeps==2);
}
'''
        parent=ROOT/'target/compositor-input-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent,prefix='run-'))
        for name,text,success in [('production',fixture,True),('always-sleep',fixture.replace('if (progress)', 'if (progress && false)'),False)]:
            src=out/(name+'.cpp');src.write_text(text);binary=out/name
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror',str(src),'-o',str(binary)],check=True)
            with (out/(name+'.log')).open('w') as log:
                result=subprocess.run([str(binary)],stdout=log,stderr=log,cwd=out)
            self.assertEqual(result.returncode==0,success)
    def test_confirmed_stop_returns_without_sleep_or_another_tick(self):
        source=(ROOT/'personality/browser-shell/NativeBridge.cpp').read_text()
        body=source[source.index('static void* compositor_main'):source.index('extern "C" uint32_t aluminos_shell_v1_start_desktop')]
        body=body.replace('nanosleep(', 'fake_sleep(')
        fixture='''#include <cassert>
#include <cstdint>
#include <ctime>
static int ticks=0,enters=0;
void aluminos_compositor_v1_enter() { ++enters; }
uint32_t aluminos_compositor_v1_tick() { ++ticks; assert(ticks<=2); return ticks==1 ? 1 : 2; }
int fake_sleep(timespec*,timespec*) { assert(false);return 0; }
'''+body+'''
int main() {assert(compositor_main(nullptr)==nullptr);assert(ticks==2 && enters==1);}
'''
        parent=ROOT/'target/compositor-input-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent,prefix='stop-'))
        for name,text,success in [('production',fixture,True),('ignore-stop',fixture.replace('if (progress==2) return nullptr;', ''),False)]:
            src=out/(name+'.cpp');src.write_text(text);binary=out/name
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror',str(src),'-o',str(binary)],check=True)
            with (out/(name+'.log')).open('w') as log:
                result=subprocess.run([str(binary)],stdout=log,stderr=log,cwd=out)
            self.assertEqual(result.returncode==0,success)
if __name__=='__main__':unittest.main()
