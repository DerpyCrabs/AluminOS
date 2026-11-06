"""Execute the prepared GC retirement loop against a deterministic native clock."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from test_gpu_maintenance import function

SOURCE = Path(sys.argv.pop(1)) if len(sys.argv) > 1 else Path('target/ladybird-upgrade/prepared-current/ladybird')


class DecommitBudget(unittest.TestCase):
    def test_retirement_yields_between_complete_operations_without_losing_slots(self):
        method = function((SOURCE / 'Libraries/LibGC/BlockAllocator.cpp').read_text(),
                          'void DecommitWorker::process_one(')
        fixture = r'''
#include <cassert>
#include <cstdint>
#include <vector>
#include <utility>
using i64=int64_t;
using std::size_t;
template<class T>struct Vector:std::vector<T> {void append(T v){this->push_back(v);}};
template<class T>T move(T& value){T result=std::move(value);value={};return result;}
struct Mutex {bool locked=false;};
struct MutexLocker {Mutex& m;MutexLocker(Mutex& v):m(v){assert(!m.locked);m.locked=true;}~MutexLocker(){m.locked=false;}};
struct BlockAllocator {Mutex m_mutex;bool m_in_decommit_registry=true;Vector<void*> m_freshly_freed,m_blocks;};
struct DecommitWorker {void process_one(BlockAllocator&);};
static i64 clock_ns=0,cost_ns=0,last_yield=0;
static size_t retired=0,yields=0;
static BlockAllocator* allocator;
struct MonotonicTime {static MonotonicTime now(){return {};}i64 nanoseconds(){return clock_ns;}};
void madvise_block_for_decommit(void* block){
    assert(!allocator->m_mutex.locked);
    assert(reinterpret_cast<uintptr_t>(block)==retired+1);
    clock_ns+=cost_ns;++retired;
}
void yield_during_decommit(){
    assert(!allocator->m_mutex.locked);
    assert(retired>0);
    // Budget may be exceeded by one indivisible retirement, never a whole batch.
    assert(clock_ns-last_yield<=1'000'000+cost_ns);
    clock_ns+=10'000'000; // Other tasks run; their time is not our next work budget.
    last_yield=clock_ns;++yields;
}
METHOD
int main(){
    for(auto cost:{i64(0),i64(100'000),i64(2'000'000)}){
        BlockAllocator a;allocator=&a;clock_ns=last_yield=0;retired=yields=0;cost_ns=cost;
        for(uintptr_t i=1;i<=130;++i)a.m_freshly_freed.append(reinterpret_cast<void*>(i));
        DecommitWorker{}.process_one(a);
        assert(retired==130&&a.m_blocks.size()==130&&a.m_freshly_freed.empty());
        assert(!a.m_in_decommit_registry&&!a.m_mutex.locked);
        if(!cost)assert(yields==2); // Count bound still works with a stationary clock.
        else if(cost>1'000'000)assert(yields==130);
        else assert(yields>=13);
        for(uintptr_t i=0;i<130;++i)assert(reinterpret_cast<uintptr_t>(a.m_blocks[i])==i+1);
    }
}
'''.replace('METHOD', method)
        with tempfile.TemporaryDirectory(prefix='aluminos-gc-budget-') as directory:
            path = Path(directory)
            (path / 'test.cpp').write_text(fixture)
            subprocess.run(['c++', '-std=c++20', '-DAK_OS_ALUMINOS', '-Wall', '-Wextra', '-Werror',
                            str(path / 'test.cpp'), '-o', str(path / 'test')], check=True)
            subprocess.run([str(path / 'test')], check=True)


if __name__ == '__main__':
    unittest.main()
