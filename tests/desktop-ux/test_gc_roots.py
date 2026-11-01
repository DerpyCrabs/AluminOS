"""Exercise the collector's real snapshot declaration against libc setjmp.

Poison only storage owned by the test object, not a caller stack or GC roots.
The negative control leaves signal-mask/padding bytes looking like pointers.
"""
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'personality/browser-shell'))
import gc_roots

class RegisterSnapshot(unittest.TestCase):
    def test_partial_libc_write_cannot_leave_fake_pointer_words(self):
        source=(ROOT/'toolchains/cxx/arm-browser/derivative13/source/Heap.cpp').read_text()
        patched=gc_roots.patch(source)
        parent=ROOT/'target/gc-snapshot-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='run-',dir=parent))
        for name,text,success in [('production',patched,True),('uninitialized',source,False)]:
            declaration=re.findall(r'    jmp_buf buf[^\n]*;',text)
            self.assertEqual(len(declaration),1)
            fixture=r'''
#include <setjmp.h>
#include <cassert>
#include <cstdint>
#include <cstring>
#include <new>
struct Snapshot { DECLARATION };
extern Snapshot* make_snapshot(void*);
int main() {
    alignas(Snapshot) unsigned char storage[sizeof(Snapshot)];
    std::memset(storage,0xa5,sizeof(storage));
    auto* snapshot=make_snapshot(storage);
    auto result=setjmp(snapshot->buf);
    if (!result) longjmp(snapshot->buf,7);
    assert(result==7); // Real register restore, not a fake setjmp implementation.
    for (size_t offset=0;offset+sizeof(uintptr_t)<=sizeof(snapshot->buf);offset+=sizeof(uintptr_t)) {
        uintptr_t word;std::memcpy(&word,storage+offset,sizeof(word));
        assert(word!=uintptr_t(0xa5a5a5a5a5a5a5a5ULL));
    }
}
'''.replace('DECLARATION',declaration[0])
            run=output/name;run.mkdir();(run/'main.cpp').write_text(fixture)
            (run/'construct.cpp').write_text('#include <setjmp.h>\n#include <new>\nstruct Snapshot {'+declaration[0]+'};\nSnapshot* make_snapshot(void* storage) {return new(storage) Snapshot;}\n')
            with (run/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror',str(run/'main.cpp'),str(run/'construct.cpp'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            with (run/'run.log').open('w') as log:
                result=subprocess.run([str(run/'test')],cwd=run,stdout=log,stderr=subprocess.STDOUT)
            self.assertEqual(result.returncode==0,success)
        print('GC register snapshot controls:',output)

class SafepointLifetime(unittest.TestCase):
    def test_deferred_and_post_gc_work_restore_conservative_scanning(self):
        source=(ROOT/'toolchains/cxx/arm-browser/derivative13/source/Heap.cpp').read_text()
        patched=gc_roots.patch(source)
        decision=patched.split('    bool native_stack_has_roots =',1)[1].split('    if (native_stack_has_roots)',1)[0]
        entry=patched[patched.index('void AluminOSShell::collect_at_safepoint'):]
        fixture=r'''
#include <cassert>
#define VERIFY(x) assert(x)
namespace GC { class Heap; }
namespace AluminOSShell { void collect_at_safepoint(GC::Heap&); }
static thread_local GC::Heap* s_native_safepoint_heap=nullptr;
namespace GC {
class Heap {
public:
    bool deferred=false;
    bool boundary_scanned=false,post_gc_scanned=false;
    bool gather() {
        bool native_stack_has_roots = DECISION
    return native_stack_has_roots;
    }
    void collect_garbage() {
        if (deferred) return;
        boundary_scanned=gather();
        post_gc_scanned=gather();
    }
};
}
ENTRY
int main() {
    GC::Heap heap,other;
    assert(heap.gather());
    AluminOSShell::collect_at_safepoint(heap);
    assert(!heap.boundary_scanned && heap.post_gc_scanned);
    assert(!s_native_safepoint_heap && heap.gather());
    heap.deferred=true;
    AluminOSShell::collect_at_safepoint(heap);
    assert(!s_native_safepoint_heap && heap.gather());
    s_native_safepoint_heap=&heap;
    assert(other.gather());
    assert(s_native_safepoint_heap==&heap);
    assert(!heap.gather());
    assert(heap.gather());
}
'''.replace('DECISION',decision).replace('ENTRY',entry)
        parent=ROOT/'target/gc-snapshot-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='safepoint-',dir=parent))
        (output/'test.cpp').write_text(fixture)
        with (output/'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror',str(output/'test.cpp'),'-o',str(output/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(output/'test')],check=True)

if __name__=='__main__':unittest.main()
