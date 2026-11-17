"""Exercise the production GC mapping gate under overlapping native operations."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent

class Mapping(unittest.TestCase):
    def test_commit_preparation_excludes_other_commit_and_retirement(self):
        with tempfile.TemporaryDirectory(prefix='aluminos-gc-mapping-') as tmp:
            root=Path(tmp)
            (root/'AK').mkdir();(root/'aluminos').mkdir()
            (root/'AK/Mutex.h').write_text('''#pragma once
#include <mutex>
#include <atomic>
extern std::atomic<int> attempts;
struct Mutex {std::mutex value;};
struct MutexLocker {Mutex& m;MutexLocker(Mutex& v):m(v){++attempts;m.value.lock();}~MutexLocker(){m.value.unlock();}};
''')
            (root/'AK/NeverDestroyed.h').write_text('''#pragma once
template<class T>struct NeverDestroyed {T value;T& get(){return value;}};
''')
            (root/'aluminos/runtime-v1.h').write_text('''#pragma once
#include <cstddef>
int aluminos_libc_v1_AnonCommit(void*,size_t);
int aluminos_libc_v1_AnonDecommit(void*,size_t);
''')
            (root/'test.cpp').write_text(r'''
#include "GcMapping.h"
#include <cassert>
#include <thread>
#include <chrono>
std::atomic<int> attempts{0},active{0},entered{0},commits{0},decommits{0};
std::atomic<bool> release_first{false};
int operation(bool commit,void* address,size_t bytes){
    assert(bytes==16384);assert(address);
    // A native reservation rejects overlap even for disjoint block addresses.
    assert(active.fetch_add(1)==0);
    int index=entered.fetch_add(1);
    if(index==0)while(!release_first.load())std::this_thread::yield();
    for(int i=0;i<100;++i)std::this_thread::yield();
    if(commit)++commits;else ++decommits;
    assert(active.fetch_sub(1)==1);
    return address==reinterpret_cast<void*>(0x40000)?16:0;
}
int aluminos_libc_v1_AnonCommit(void* p,size_t n){return operation(true,p,n);}
int aluminos_libc_v1_AnonDecommit(void* p,size_t n){return operation(false,p,n);}
void await(std::atomic<int>& value,int wanted){
    auto end=std::chrono::steady_clock::now()+std::chrono::seconds(5);
    while(value.load()<wanted){assert(std::chrono::steady_clock::now()<end);std::this_thread::yield();}
}
int main(){
    std::thread a([]{assert(AluminOS::gc_commit(reinterpret_cast<void*>(0x10000),16384)==0);});
    await(entered,1);
    std::thread b([]{assert(AluminOS::gc_commit(reinterpret_cast<void*>(0x20000),16384)==0);});
    std::thread c([]{assert(AluminOS::gc_decommit(reinterpret_cast<void*>(0x30000),16384)==0);});
    await(attempts,3);assert(entered==1);release_first=true;
    a.join();b.join();c.join();assert(commits==2&&decommits==1&&active==0);
    // Preserve native failures (including pin-related Busy); release the lock
    // after failure so the next caller can proceed. Never retry or hide errors.
    assert(AluminOS::gc_decommit(reinterpret_cast<void*>(0x40000),16384)==16);
    assert(AluminOS::gc_commit(reinterpret_cast<void*>(0x50000),16384)==0);
}
''')
            subprocess.run(['c++','-std=c++20','-pthread','-Wall','-Wextra','-Werror','-I'+str(root),'-I'+str(ROOT/'runtime'),str(root/'test.cpp'),'-o',str(root/'test')],check=True)
            subprocess.run([str(root/'test')],check=True,timeout=15)

if __name__=='__main__':unittest.main()
