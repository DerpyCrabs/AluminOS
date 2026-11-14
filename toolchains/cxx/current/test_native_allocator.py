#!/usr/bin/env python3
"""Execute actual current mlibc policy methods and frg on the build host."""
import argparse
from pathlib import Path
import subprocess
import native_allocator

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--sdk',type=Path,required=True)
p.add_argument('--output',type=Path,required=True)
a=p.parse_args();sdk=a.sdk.resolve();out=a.output.resolve();out.mkdir(parents=True,exist_ok=True)
header=(sdk/'native-source/mlibc/options/internal/include/mlibc/allocator.hpp').read_text()
source=(sdk/'native-source/mlibc/options/internal/generic/allocator.cpp').read_text()
pre=r'''
#include <frg/sharded_slab.hpp>
#include <mutex>
#include <thread>
#include <cstdlib>
#include <cstdio>
#include <cstring>
#define __ensure(x) do { if (!(x)) std::abort(); } while(0)
using FutexLock=std::mutex;
struct Lease {void* p;size_t n;};
Lease leases[128]{};std::mutex guard;size_t last_bytes, map_calls, free_calls;
int allocate_raw(size_t n,size_t alignment,void**out){
 void*p=nullptr;int e=posix_memalign(&p,alignment,n);if(e)return e;
 std::lock_guard lock(guard);
 for(auto& l:leases)if(!l.p){l={p,n};*out=p;last_bytes=n;++map_calls;return 0;}
 std::abort();
}
int release_raw(void*p,size_t n){
 std::lock_guard lock(guard);
 for(auto& l:leases)if(l.p==p){__ensure(l.n==n);std::free(p);l={};++free_calls;return 0;}
 std::abort();
}
extern "C" int aluminos_libc_v1_AnonAllocateAligned(size_t n,size_t a,void**p){return allocate_raw(n,a,p);}
namespace mlibc {
struct AnonAllocate{};struct AnonFree{};
template<class T>struct Dispatch;
template<>struct Dispatch<AnonAllocate>{int operator()(size_t n,void**p){return allocate_raw(n,4096,p);}};
template<>struct Dispatch<AnonFree>{int operator()(void*p,size_t n){return release_raw(p,n);}};
template<class T>int sysdep(auto...args){return Dispatch<T>{}(args...);}
}
using mlibc::AnonAllocate;using mlibc::AnonFree;
'''
test=r'''
struct Policy:ShardedSlabBasePolicy {using mutex_type=FutexLock;static constexpr bool support_overaligned=true;};
int main(){
 frg::sharded_slab::domain<Policy> domain;
 frg::sharded_slab::pool<Policy> owner{&domain};
 for(size_t size:{size_t(413117),size_t(1048576),size_t(65536)}){
  auto before=map_calls;void*p=owner.allocate(size);__ensure(p&&map_calls==before+1);
  size_t expected=(4096+size+(ALIGNED_POLICY?0:262143)+4095)&~size_t(4095);
  __ensure(last_bytes==expected);std::memset(p,0x57,size);
  std::thread worker([&]{frg::sharded_slab::pool<Policy> remote{&domain};
   for(size_t i=0;i<size;++i)__ensure(static_cast<unsigned char*>(p)[i]==0x57);
   remote.deallocate(p);
  });worker.join();__ensure(free_calls==map_calls);
 }
 for(size_t alignment:{size_t(4096),size_t(65536),size_t(524288)}){
  void*p=owner.allocate(70000,alignment);__ensure(p&&(reinterpret_cast<uintptr_t>(p)&(alignment-1))==0);
  std::memset(p,0x31,70000);owner.deallocate(p);
 }
 // frg retains its small node slabs. End all pool access before fixture teardown.
 for(auto&l:leases)if(l.p){std::free(l.p);l={};++free_calls;}
 __ensure(map_calls==free_calls);
 std::printf("PASS aligned=%d exact backing, contents, alignment and cross-thread release maps=%zu\n",ALIGNED_POLICY,map_calls);
}
'''
for aligned in (False,True):
 h=native_allocator.header(header) if aligned else header
 s=native_allocator.source(source) if aligned else source
 h=h[h.index('struct ShardedSlabBasePolicy {'):];h=h[:h.index('};')+2]
 s=s[s.index('void *ShardedSlabBasePolicy::map(size_t size) {'):];s=s[:s.index('\n#if !MLIBC_DEBUG_ALLOCATOR')]
 path=out/('aligned.cpp' if aligned else 'control.cpp');path.write_text(pre+h+'\n'+s+test)
 binary=path.with_suffix('')
 subprocess.run(['c++','-std=c++23','-O2','-pthread','-DALIGNED_POLICY='+str(int(aligned)),
  '-I'+str(sdk/'build/current-allocator/frg/include'),'-I'+str(sdk/'native-source/mlibc/subprojects/frigg/include'),str(path),'-o',str(binary)],check=True)
 subprocess.run([str(binary)],check=True,timeout=20)
